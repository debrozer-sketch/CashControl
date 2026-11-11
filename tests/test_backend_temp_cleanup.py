"""Очистка временных файлов в SCP-бэкенде файлового менеджера.

Регрессии:

* SCP-бэкенд чистил temp только при RemoteFilesError: отмена или иная
  ошибка посреди передачи оставляла недокачанный файл на кассе навсегда.

Сторожа неактивности asyncssh-бэкенда сняты вместе с ним (кусочек 8):
зависший шаг протокола умирает внутри ядра (STEP_TIMEOUT).
"""

from __future__ import annotations

import asyncio

import pytest

from cashcontrol.builtin.file_manager.models import (
    TransferOptions,
)
from cashcontrol.builtin.file_manager.scp_backend import ScpShellBackend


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


class _ScpBackend(ScpShellBackend):
    def __init__(self, runner, scp) -> None:
        super().__init__(runner, scp, timeout=None)
        self._runner = runner
        self._scp = scp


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
