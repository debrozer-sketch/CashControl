"""Фасад транспортов файлового менеджера: выбор и сборка бэкенда.

Модуль вмещал весь транспорт (1500 строк), затем разъехался по соседним
модулям по своим швам; с кусочка 8 транспорт — только ядро: kernel-SFTP
там, где подсистема есть (Ubuntu/openssh), иначе kernel-shell и kernel-
SCP (dropbear/TinyCore). asyncssh снят целиком: потребители (включая
тесты) продолжают импортировать из ``backends``.
"""

from __future__ import annotations

import asyncio
import logging
from typing import TYPE_CHECKING, NamedTuple

from cashcontrol.builtin.file_manager.kernel_transport import (
    KernelScpProvider,
    KernelShellRunner,
)
from cashcontrol.builtin.file_manager.known_hosts import (
    HostKeyStore,
    default_config_dir,
    default_known_hosts_path,
    host_expr,
    migrate_legacy_known_hosts,
)
from cashcontrol.builtin.file_manager.scp_backend import (
    BUSYBOX_STAT_FMT,
    GNU_STAT_FMT,
    PROBE_BUSYBOX,
    PROBE_GNU,
    PROBE_LS,
    ParsedStat,
    ScpShellBackend,
    build_ls_command,
    build_ls_la_command,
    build_readlink_command,
    build_stat_command,
    build_test_dir_command,
    parse_busybox_stat_line,
    parse_gnu_stat_line,
    parse_ls_la_line,
)
from cashcontrol.core.sftp import SFTP_STALL_TIMEOUT

if TYPE_CHECKING:
    from cashcontrol.builtin.file_manager.models import RemoteFsBackend

logger = logging.getLogger("cashcontrol.builtin.file_manager.backends")

SFTP_SUBSYSTEM_TIMEOUT = 15.0


class BackendChoice(NamedTuple):
    """Выбранный транспорт: бэкенд, владение соединением, способ работы."""

    backend: RemoteFsBackend
    close_backend: bool
    used_sftp: bool


async def build_remote_backend(
    kernel_session: object | None,
    *,
    timeout: float | None = None,
) -> BackendChoice:
    """Выбрать транспорт ядра: kernel-SFTP, иначе kernel-shell и SCP.

    SFTP-подсистемы нет у dropbear, TinyCore и вендорских сборок — там
    листинги идут через persist-shell ядра, переносы через SCP-1.

    Соединением владеет вызывающий: сессия кассы может пользоваться им
    и после работы бэкенда (бэкенд только вешает каналы).
    """
    if kernel_session is None:
        raise RuntimeError("нет транспорта: kernel-сессия не задана")

    from cashcontrol.core.sftp import KernelSftpBackend

    try:
        sftp = await asyncio.to_thread(kernel_session.open_sftp)
    except RuntimeError as exc:
        tag = str(exc).split(":", 1)[0]
        if tag not in ("sftp_no_subsystem", "sftp_timeout"):
            raise
        logger.info("SFTP-подсистема недоступна в ядре (%s), фолбэк", tag)
    else:
        return BackendChoice(
            backend=KernelSftpBackend(
                sftp, ssh_session=kernel_session, host=getattr(kernel_session, "host", "")
            ),
            close_backend=False,
            used_sftp=True,
        )

    runner = KernelShellRunner(kernel_session, timeout=timeout)
    return BackendChoice(
        backend=ScpShellBackend(runner, KernelScpProvider(kernel_session), timeout=timeout),
        close_backend=False,
        used_sftp=False,
    )


__all__ = [
    "BUSYBOX_STAT_FMT",
    "GNU_STAT_FMT",
    "PROBE_BUSYBOX",
    "PROBE_GNU",
    "PROBE_LS",
    "SFTP_STALL_TIMEOUT",
    "SFTP_SUBSYSTEM_TIMEOUT",
    "BackendChoice",
    "HostKeyStore",
    "KernelScpProvider",
    "KernelShellRunner",
    "ParsedStat",
    "ScpShellBackend",
    "build_ls_command",
    "build_ls_la_command",
    "build_readlink_command",
    "build_remote_backend",
    "build_stat_command",
    "build_test_dir_command",
    "default_config_dir",
    "default_known_hosts_path",
    "host_expr",
    "migrate_legacy_known_hosts",
    "parse_busybox_stat_line",
    "parse_gnu_stat_line",
    "parse_ls_la_line",
]
