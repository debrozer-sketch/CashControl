"""Волна 3: жизненный цикл SSH-каналов, параллельный connect, таймауты scp.

Дефекты подтверждены по исходнику asyncssh:
- conn.run() = create_process + wait (connection.py:4645); wait() при
  таймауте только бросает TimeoutError (process.py:1563) — канал оставался
  открытым с живым удалённым процессом;
- параллельные connect() проходили проверку _conn до dial'а — два
  транспорта, первый без владельца;
- asyncssh.scp без таймаута зависает навсегда при молчаливом обрыве
  (keepalive отключён по умолчанию).
"""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

from cashcontrol.core.ssh import SSHConnectionError, SSHSession


def _session(timeout: float = 5.0) -> tuple[SSHSession, dict]:
    """SSHSession без сети: фейковое соединение и счётчики."""
    sess = SSHSession.__new__(SSHSession)
    sess.host = "10.0.0.5"
    sess.port = 22
    sess.login = "tc"
    sess.timeout = timeout
    sess._conn = None
    sess._successful_password = None
    sess._channel_semaphore = asyncio.Semaphore(4)
    sess._connect_lock = asyncio.Lock()
    sess._password_manager = SimpleNamespace(
        get_passwords_for_ip=lambda *a, **kw: [],
        cache_success=lambda *a, **kw: None,
    )
    counters: dict = {"dial": 0, "terminated": [], "closed": []}
    return sess, counters


class _FakeProcess:
    """Процесс, который никогда не завершается сам."""

    def __init__(self, counters: dict, name: str = "cmd"):
        self._counters = counters
        self.name = name
        self.stdout = self.stderr = None

    async def wait(self, check: bool = False, timeout=None):
        await asyncio.sleep(3600)
        return SimpleNamespace(stdout=b"", stderr=b"", exit_status=0)

    def terminate(self):
        self._counters["terminated"].append(self.name)

    def close(self):
        self._counters["closed"].append(self.name)


@pytest.mark.asyncio
async def test_execute_timeout_terminates_remote_process():
    """Таймаут execute гасит удалённый процесс и канал.

    Было: wait_for(conn.run(...)) — run() это create_process+wait, wait()
    на таймауте не закрывал канал: процесс продолжал жить на кассе,
    канал занимал слот семафора до обрыва транспорта.
    """
    sess, counters = _session()

    async def _mk_process(cmd, encoding=None):
        return _FakeProcess(counters)

    sess._conn = SimpleNamespace(is_closed=lambda: False, create_process=_mk_process)

    with pytest.raises(asyncio.TimeoutError):
        await sess.execute("sleep 999", timeout=0.05)

    assert counters["terminated"] == ["cmd"], (
        "удалённый процесс не остановлен по таймауту команды")


@pytest.mark.asyncio
async def test_execute_cancel_terminates_remote_process():
    """Внешняя отмена задачи execute тоже гасит процесс (CancelledError
    пробрасывается, не превращаясь в ошибку соединения)."""
    sess, counters = _session()

    async def _mk_process(cmd, encoding=None):
        return _FakeProcess(counters)

    sess._conn = SimpleNamespace(is_closed=lambda: False, create_process=_mk_process)

    task = asyncio.ensure_future(sess.execute("long op", timeout=30))
    await asyncio.sleep(0.05)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task

    assert counters["terminated"] == ["cmd"]


@pytest.mark.asyncio
async def test_parallel_connect_creates_single_connection():
    """Два параллельных connect — один dial, второй ждёт блокировку.

    Было: оба вызова проходили проверку _conn до dial'а и создавали два
    транспорта; ссылка перезаписывалась, первый транспорт утекал.
    """
    sess, counters = _session()

    async def _fake_dial(password, verify_host_key):
        counters["dial"] += 1
        await asyncio.sleep(0.1)  # handshake
        conn = SimpleNamespace(
            is_closed=lambda: False, get_server_host_key=lambda: None,
            close=lambda: counters["closed"].append("conn"),
        )

        async def _noop():
            return None

        conn.wait_closed = _noop
        return conn

    sess._dial = _fake_dial
    sess._is_host_known = lambda: True
    sess._password_manager.get_passwords_for_ip = lambda *a, **kw: ["pw"]

    await asyncio.gather(sess.connect(), sess.connect())

    assert counters["dial"] == 1, (
        "параллельные connect создали два транспорта — первый утёк")


@pytest.mark.asyncio
async def test_execute_after_disconnect_inside_semaphore():
    """disconnect пока execute ждёт семафор — ошибка соединения, не
    AttributeError на NoneType."""
    sess, _counters = _session()
    sess._channel_semaphore = asyncio.Semaphore(1)

    holder = asyncio.ensure_future(sess._channel_semaphore.acquire())
    await holder

    task = asyncio.ensure_future(sess.execute("cmd", timeout=5))
    await asyncio.sleep(0.05)
    sess._conn = None  # disconnect
    sess._channel_semaphore.release()

    with pytest.raises(SSHConnectionError):
        await task


@pytest.mark.asyncio
async def test_upload_stall_timeout_kills_silent_transfer(monkeypatch, tmp_path):
    """Молчаливая передача без прогресса обрывается сторожем неактивности.

    Было: asyncssh.scp без таймаута — сеть умерла без RST, операция
    висела вечно, ни ошибки, ни результата.
    """

    sess, _counters = _session()
    sess._conn = SimpleNamespace(is_closed=lambda: False)

    cancelled = []

    def _factory(progress):
        fut = asyncio.get_running_loop().create_future()
        orig_cancel = fut.cancel

        def _cancel():
            cancelled.append(True)
            orig_cancel()

        fut.cancel = _cancel
        return fut

    # Сторож опрашивает каждые TRANSFER_POLL_INTERVAL; без прогресса
    # stall_timeout истекает быстро
    with pytest.raises(asyncio.TimeoutError, match="stalled"):
        await sess._guarded_transfer(_factory, timeout=None, stall_timeout=0.3,
                                     caller_progress=None)

    assert cancelled, "зависшая передача не отменена — канал остался бы открытым"


@pytest.mark.asyncio
async def test_transfer_with_progress_is_not_stalled(monkeypatch, tmp_path):
    """Живая, но медленная передача не обрывается: каждый блок прогресса
    сбрасывает счётчик неактивности."""

    sess, _counters = _session()
    sess._conn = SimpleNamespace(is_closed=lambda: False)

    calls = {"n": 0}

    async def _slow_but_alive(progress):
        # «Передача» 6 блоков с паузой больше poll-интервала, но меньше stall
        for i in range(6):
            await asyncio.sleep(0.15)
            calls["n"] += 1
            progress("src", "dst", i * 1024, 6 * 1024)
        return SimpleNamespace(stdout=b"", stderr=b"", exit_status=0)

    def _factory(progress):
        return asyncio.ensure_future(_slow_but_alive(progress))

    async with asyncio.timeout(5):
        await sess._guarded_transfer(_factory, timeout=None, stall_timeout=1.0,
                                     caller_progress=None)
    assert calls["n"] == 6


@pytest.mark.asyncio
async def test_transfer_cancel_closes_transfer_task(monkeypatch, tmp_path):
    """Внешняя отмена закрывает передачу: задача отменена, CancelledError
    пробрасывается как есть."""
    sess, _counters = _session()
    sess._conn = SimpleNamespace(is_closed=lambda: False)

    cancelled = []

    def _factory(progress):
        fut = asyncio.get_running_loop().create_future()
        orig_cancel = fut.cancel

        def _cancel():
            cancelled.append(True)
            orig_cancel()

        fut.cancel = _cancel
        return fut

    task = asyncio.ensure_future(
        sess._guarded_transfer(_factory, timeout=None, stall_timeout=None,
                               caller_progress=None))
    await asyncio.sleep(0.05)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    assert cancelled, "отмена не дошла до задачи передачи"


@pytest.mark.asyncio
async def test_total_timeout_bounds_live_transfer():
    """Явный общий timeout ограничивает даже продолжающую идти передачу."""
    sess, _counters = _session()
    sess._conn = SimpleNamespace(is_closed=lambda: False)

    async def _endless(progress):
        while True:
            await asyncio.sleep(0.05)
            progress("src", "dst", 1, 2)  # прогресс есть — stall не сработает

    def _factory(progress):
        return asyncio.ensure_future(_endless(progress))

    with pytest.raises(asyncio.TimeoutError, match="exceeded"):
        await sess._guarded_transfer(_factory, timeout=0.3, stall_timeout=None,
                                     caller_progress=None)


@pytest.mark.asyncio
async def test_progress_handler_still_called_for_caller():
    """Собственный progress_handler вызывающего вызывается на каждый блок —
    отчёт прогресса в collect_logs продолжает работать."""
    sess, _counters = _session()
    sess._conn = SimpleNamespace(is_closed=lambda: False)
    seen = []

    async def _transfer(progress):
        progress("src", "dst", 50, 100)
        progress("src", "dst", 100, 100)
        return SimpleNamespace()

    def _factory(progress):
        return asyncio.ensure_future(_transfer(progress))

    await sess._guarded_transfer(_factory, timeout=None, stall_timeout=None,
                                 caller_progress=lambda s, d, c, t: seen.append((c, t)))
    assert seen == [(50, 100), (100, 100)]
