"""Kernel-shell/SCP транспорт для file_manager (кусочек 8).

Тонкие адаптеры над cashcore.SshSession: shell_run (persist-shell с
маркерной рамкой) и scp_upload/scp_download (протокол SCP-1). Роли —
паритет прежних SSHShellRunner/SSHScpProvider из asyncssh: .run() с
ShellResult, transfer_section для сериализации «shell-команда против
scp-канала», upload/download для ScpShellBackend.

Блокирующие вызовы ядра уходят в asyncio.to_thread — async-интерфейс
для потребителя сохранён.
"""

from __future__ import annotations

import asyncio
import logging
from contextlib import asynccontextmanager
from typing import TYPE_CHECKING

from cashcontrol.builtin.file_manager.models import ShellResult

if TYPE_CHECKING:
    from collections.abc import AsyncIterator
    from pathlib import Path

logger = logging.getLogger("cashcontrol.builtin.file_manager.kernel_transport")


class KernelShellRunner:
    """Shell-примитивы через persist-shell канала ядра.

    ``run(command, timeout)`` → ShellResult: stderr всегда пуст (рамка
    ядра мержит его в stdout — паритет _3). transfer_section держит
    общий asyncio.Lock с провайдером SCP: на dropbear shell-команды и
    scp-канал на одном соединении смешивать нельзя.
    """

    def __init__(self, session: object, timeout: float | None = None, lock: asyncio.Lock | None = None) -> None:
        self._session = session
        self.timeout = timeout if timeout is not None else 15.0
        self._lock = lock if lock is not None else asyncio.Lock()

    async def run(self, command: str, timeout: float | None = None) -> ShellResult:
        effective = timeout if timeout is not None else self.timeout
        async with self._lock:
            result = await asyncio.to_thread(
                self._session.shell_run, command, effective
            )
        return ShellResult(
            stdout=result["stdout"].encode("utf-8", errors="replace"),
            stderr=b"",
            exit_code=result["exit_code"],
        )

    @asynccontextmanager
    async def transfer_section(self) -> AsyncIterator[None]:
        """Держать shell-лок на время scp-переноса (паритет _3)."""
        async with self._lock:
            yield


class KernelScpProvider:
    """SCP-переносы поверх той же kernel-сессии.

    Отдельный протокольный канал на каждый вызов внутри ядра. Лока
    здесь НЕТ: ScpShellBackend зовёт upload/download строго под
    transfer_section раннера — общий asyncio.Lock уже удержан; второй
    лок дал бы дедлок.
    """

    def __init__(self, session: object) -> None:
        self._session = session

    async def upload(
        self, local: str | Path, remote: str, preserve: bool = True
    ) -> None:
        await asyncio.to_thread(
            self._session.scp_upload, str(local), remote, preserve
        )

    async def download(
        self, remote: str, local: str | Path, preserve: bool = True
    ) -> None:
        await asyncio.to_thread(
            self._session.scp_download, remote, str(local), preserve
        )
