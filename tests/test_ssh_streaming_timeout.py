"""CC-04: таймаут execute_streaming не ограничивал время операции.

Было: wait_for(process.wait()) стоял после цикла чтения stdout — зависший
stdout никогда не доходил до таймаута, сбор логов мог висеть вечно.
Стало: общий deadline на чтение stdout+stderr (параллельно) и на
завершение процесса, при сбое — terminate и очистка reader-задач.
"""

from __future__ import annotations

import asyncio
import contextlib
from types import SimpleNamespace

import pytest

from cashcontrol.core.ssh import SSHSession


class _FakeStdStream:
    """stdout: отдаёт строки, потом EOF или зависает навсегда."""

    def __init__(self, lines: list[bytes], hang: bool = False,
                 delay: float = 0.0) -> None:
        self._lines = list(lines)
        self._hang = hang
        self._delay = delay

    async def readline(self) -> bytes:
        if self._lines:
            if self._delay:
                await asyncio.sleep(self._delay)
            return self._lines.pop(0)
        if self._hang:
            await asyncio.Event().wait()  # никогда
        return b""


class _FakeProcess:
    def __init__(self, stdout_lines=None, hang=False, stderr_data=b"",
                 delay=0.0) -> None:
        self.stdout = _FakeStdStream(stdout_lines or [], hang=hang, delay=delay)
        self.stderr = SimpleNamespace(read=self._read_stderr)
        self._stderr_data = stderr_data
        self.exit_status = None
        self.terminated = False

    async def _read_stderr(self) -> bytes:
        await asyncio.sleep(0)
        return self._stderr_data

    async def wait(self) -> int:
        self.exit_status = 0
        return 0

    def terminate(self) -> None:
        self.terminated = True


class _FakeConn:
    def __init__(self, process: _FakeProcess) -> None:
        self._process = process

    def is_closed(self) -> bool:
        return False

    async def create_process(self, command, encoding=None):
        return self._process


def _session(process: _FakeProcess) -> SSHSession:
    sess = SSHSession.__new__(SSHSession)
    sess.host = "10.0.0.7"
    sess.port = 22
    sess.timeout = 5
    sess._conn = _FakeConn(process)
    sess._channel_semaphore = asyncio.Semaphore(4)
    return sess


def test_streaming_normal_completion():
    proc = _FakeProcess(stdout_lines=[b"one\n", b"two\n"], stderr_data=b"warn\n")
    seen = []
    result = asyncio.run(
        _session(proc).execute_streaming("cmd", timeout=5, on_line=seen.append)
    )
    assert result.success and result.exit_code == 0
    assert result.stdout == "one\ntwo\n"
    assert result.stderr == "warn\n"
    assert seen == ["one\n", "two\n"]


def test_streaming_hung_stdout_hits_timeout():
    """Зависший stdout обязан упереться в общий таймаут, а не висеть вечно."""
    proc = _FakeProcess(stdout_lines=[b"start\n"], hang=True)
    with pytest.raises(asyncio.TimeoutError):
        asyncio.run(_session(proc).execute_streaming("cmd", timeout=0.3))
    assert proc.terminated, "процесс должен быть погашен по таймауту"


def test_streaming_big_stderr_does_not_deadlock():
    """Параллельное чтение: большой stderr не блокирует stdout."""
    big_stderr = (b"x" * 65536 + b"\n") * 40
    proc = _FakeProcess(
        stdout_lines=[f"line{i}\n".encode() for i in range(50)],
        stderr_data=big_stderr, delay=0.01,
    )
    result = asyncio.run(_session(proc).execute_streaming("cmd", timeout=10))
    assert result.success
    assert len(result.stdout.splitlines()) == 50
    assert len(result.stderr) > 1024 * 1024


def test_streaming_external_cancel_terminates():
    """Внешняя отмена asyncio-задачи гасит удалённый процесс и readers."""
    proc = _FakeProcess(stdout_lines=[b"a\n"], hang=True)

    async def _run():
        task = asyncio.create_task(
            _session(proc).execute_streaming("cmd", timeout=10)
        )
        await asyncio.sleep(0.2)
        task.cancel()
        with contextlib.suppress(asyncio.CancelledError):
            await task

    asyncio.run(_run())
    assert proc.terminated


def test_streaming_leaves_no_pending_readers():
    """После таймаута не остаётся незавершённых reader-задач."""
    proc = _FakeProcess(stdout_lines=[b"a\n"], hang=True)

    async def _run():
        with contextlib.suppress(asyncio.TimeoutError):
            await _session(proc).execute_streaming("cmd", timeout=0.2)
        await asyncio.sleep(0)
        pending = [t for t in asyncio.all_tasks()
                   if t is not asyncio.current_task() and not t.done()]
        return pending

    pending = asyncio.run(_run())
    assert pending == [], f"висят задачи: {pending}"


def test_streaming_hang_within_timeout_succeeds():
    """Долгая, но укладывающаяся в лимит команда отрабатывает штатно."""
    proc = _FakeProcess(
        stdout_lines=[b"l1\n", b"l2\n"], delay=0.15, stderr_data=b""
    )
    result = asyncio.run(_session(proc).execute_streaming("cmd", timeout=5))
    assert result.success and result.stdout == "l1\nl2\n"
