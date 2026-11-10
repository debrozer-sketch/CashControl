"""Очистка временных файлов и сторож неактивности в бэкендах файлового менеджера.

Регрессии:

* ``except BaseException`` в sftp-бэкенде превращал CancelledError в
  RemoteFilesError — отмена выглядела как ошибка передачи, а задача
  формально завершалась;
* SCP-бэкенд чистил temp только при RemoteFilesError: отмена или иная
  ошибка посреди передачи оставляла недокачанный файл на кассе навсегда;
* SFTP-передача без прогресса (мёртвая сеть) висела вечно — сторожа
  был только у core/ssh.py.
"""

from __future__ import annotations

import asyncio

import pytest

from cashcontrol.builtin.file_manager.models import (
    TransferOptions,
)
from cashcontrol.builtin.file_manager.scp_backend import ScpShellBackend
from cashcontrol.builtin.file_manager.sftp_backend import (
    SFTP_POLL_INTERVAL,
    SftpBackend,
    _guarded_sftp_transfer,
)


class _FakeSftp:
    """SFTP-клиент: put/write «заливают» temp, remove запоминает вызовы."""

    def __init__(self) -> None:
        self.removed: list[str] = []
        self.put_progress: list | None = None

    async def put(self, local, remote, preserve=False, recurse=False, progress_handler=None):
        if recurse:
            raise NotImplementedError
        self.put_progress = progress_handler
        if progress_handler:
            progress_handler(local, remote, 0, 100)

    async def get(self, remote, local, preserve=False, recurse=False, progress_handler=None):
        if progress_handler:
            progress_handler(remote, local, 0, 100)

    async def remove(self, path):
        self.removed.append(path)

    async def posix_rename(self, old, new):
        pass

    async def lstat(self, path):
        raise OSError("нет такого файла")

    async def chmod(self, path, mode):
        pass


class _Backend(SftpBackend):
    """SftpBackend с подменённым SFTP-клиентом."""

    def __init__(self, fake: _FakeSftp) -> None:
        super().__init__()
        self._fake = fake

    async def _ensure_sftp(self):
        return self._fake


class _HangingPutSftp(_FakeSftp):
    """put «висит» в сети: отмена приходит посреди передачи."""

    async def put(self, local, remote, preserve=False, recurse=False, progress_handler=None):
        if progress_handler:
            progress_handler(local, remote, 0, 100)
        await asyncio.sleep(30)


def test_sftp_cancelled_cleans_temp_and_propagates():
    """Отмена атомарной загрузки: temp удалён, CancelledError не превращён."""
    backend = _Backend(_HangingPutSftp())

    async def scenario():
        task = asyncio.ensure_future(
            backend.upload(
                __import__("pathlib").Path("local.bin"),
                "/remote/file.bin",
                TransferOptions(atomic=True),
            )
        )
        # Дать задаче дойти до put, затем отменить её снаружи — так же,
        # как это делает TransferQueue.cancel.
        await asyncio.sleep(0.05)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task

    asyncio.run(scenario())
    assert backend._fake.removed, "temp-файл на кассе должен быть удалён при отмене"


def test_sftp_stall_watchdog_aborts_silent_transfer():
    """Нет прогресса дольше stall_timeout — TimeoutError, а не вечное висение."""

    async def scenario():
        started = asyncio.Event()

        async def fake_put(local, remote, preserve=False, recurse=False, progress_handler=None):
            # Обработчик приходит от сторожа: прогресса не будет никогда.
            started.set()
            await asyncio.sleep(30)

        class _Sftp:
            put = staticmethod(fake_put)

        class _B(_Backend):
            async def _ensure_sftp(self):
                return _Sftp()

        _B(_FakeSftp())
        with pytest.raises(TimeoutError, match="stalled"):
            await _guarded_sftp_transfer(
                lambda handler: fake_put("l", "r", progress_handler=handler),
                None,
                stall_timeout=0.2,
            )

    asyncio.run(scenario())


def test_sftp_guard_poll_interval_module_level():
    assert SFTP_POLL_INTERVAL > 0


class _FakeRunner:
    """Shell-runner: команды выполняются «успешно» и запоминаются."""

    def __init__(self) -> None:
        self.commands: list[str] = []

    async def run(self, command, timeout=None):
        self.commands.append(command)

        class _Result:
            ok = True
            stdout = ""
            stderr = ""

        return _Result()


class _HangingScp:
    """scp.upload «висит» в сети: отмена приходит посреди передачи."""

    async def upload(self, local, remote, preserve=False):
        await asyncio.sleep(30)

    async def download(self, remote, local, preserve=False):
        await asyncio.sleep(30)


def test_scp_cancelled_upload_removes_remote_temp(tmp_path):
    """Отмена SCP-загрузки: недокачанный temp убирается с кассы."""
    runner = _FakeRunner()
    backend = _ScpBackend(runner, _HangingScp())
    local = tmp_path / "local.bin"
    local.write_bytes(b"data")

    async def scenario():
        task = asyncio.ensure_future(
            backend.upload(local, "/remote/file.bin", TransferOptions(atomic=True))
        )
        await asyncio.sleep(0.05)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task

    asyncio.run(scenario())
    rm_commands = [c for c in runner.commands if c.startswith("rm -f")]
    assert rm_commands, "temp на кассе должен быть удалён при отмене"


class _ScpBackend(ScpShellBackend):
    def __init__(self, runner, scp) -> None:
        super().__init__(runner, scp, timeout=None)
        self._runner = runner
        self._scp = scp


def test_scp_write_atomic_cancelled_removes_remote_temp():
    """Отмена атомарной записи: temp_path убирается, локальный temp тоже."""
    runner = _FakeRunner()
    backend = _ScpBackend(runner, _HangingScp())

    async def scenario():
        task = asyncio.ensure_future(
            backend.write_file_atomic("/remote/cfg.txt", b"data")
        )
        await asyncio.sleep(0.05)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task

    asyncio.run(scenario())
    rm_commands = [c for c in runner.commands if c.startswith("rm -f")]
    assert rm_commands, "temp_path на кассе должен быть удалён при отмене"
