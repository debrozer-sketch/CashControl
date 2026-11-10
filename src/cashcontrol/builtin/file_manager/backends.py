"""Фасад транспортов файлового менеджера: выбор и сборка бэкенда.

Модуль раньше вмещал весь транспорт (1500 строк): known_hosts, TOFU-подключение,
shell-runner, SFTP- и SCP-бэкенды. Код разъехался по соседним модулям по своим
швам, здесь остались только выбор транспорта и реэкспорты: все потребители
(включая тесты) продолжают импортировать из ``backends``.
"""

from __future__ import annotations

import asyncio
import logging
from contextlib import suppress
from typing import TYPE_CHECKING, NamedTuple

import asyncssh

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
    SSHScpProvider,
    build_ls_command,
    build_ls_la_command,
    build_readlink_command,
    build_stat_command,
    build_test_dir_command,
    parse_busybox_stat_line,
    parse_gnu_stat_line,
    parse_ls_la_line,
)
from cashcontrol.builtin.file_manager.sftp_backend import (
    SFTP_SUBSYSTEM_TIMEOUT,
    SftpBackend,
    sftp_attrs_to_info,
)
from cashcontrol.builtin.file_manager.shell_runner import SSHShellRunner
from cashcontrol.builtin.file_manager.ssh_connect import (
    SERVER_KEY_ALGS,
    build_connect_kwargs,
    connect_with_tofu,
    translate_connect_error,
)

if TYPE_CHECKING:
    from cashcontrol.builtin.file_manager.models import RemoteFsBackend

logger = logging.getLogger("cashcontrol.builtin.file_manager.backends")


class BackendChoice(NamedTuple):
    """Выбранный транспорт: бэкенд, владение соединением, способ работы."""

    backend: RemoteFsBackend
    close_backend: bool
    used_sftp: bool


async def build_remote_backend(
    conn: asyncssh.SSHClientConnection | None,
    *,
    kernel_session: object | None = None,
    timeout: float | None = None,
    own_connection: bool = False,
    sftp_timeout: float = SFTP_SUBSYSTEM_TIMEOUT,
) -> BackendChoice:
    """Выбрать транспорт: kernel-SFTP, затем SFTP asyncssh, иначе shell и SCP.

    Срез 3в: kernel_session (cashcore.SshSession) пробуется первым —
    SFTP-канал открывается ядром; отказ подсистемы (dropbear) —
    мгновенный sftp_no_subsystem, после чего работает прежняя логика
    (проба asyncssh, фолбэк на shell и SCP). SFTP-подсистемы нет у
    dropbear, TinyCore и вендорских сборок вроде касс «Тиникор».

    Соединение закрывает вызывающий и только если оно его создал
    (``own_connection``): общим соединением продолжает пользоваться сессия
    кассы. Kernel-сессию закрывает вызывающий сам (она вне BackendChoice).
    """
    if kernel_session is not None:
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

    if conn is None:
        raise RuntimeError("нет транспорта: ни kernel-SFTP, ни asyncssh-conn")

    try:
        probe = await asyncio.wait_for(conn.start_sftp_client(), sftp_timeout)
    except (OSError, TimeoutError, asyncssh.Error):
        logger.info("SFTP-подсистема недоступна, работаем через shell и SCP")
    else:
        # У asyncssh.SFTPClient нет метода close(): есть exit() и
        # await wait_closed(). Прежний probe.close() ронял AttributeError на
        # любой кассе, где SFTP-подсистема есть, то есть ровно там, где
        # transport выбирается успешно.
        #
        # Ждём закрытия под тем же таймаутом, что и открытие: сервер,
        # не отвечающий на SSH_FXP_EXIT, иначе повесил бы выгрузку навсегда.
        probe.exit()
        with suppress(TimeoutError):
            await asyncio.wait_for(probe.wait_closed(), sftp_timeout)
        return BackendChoice(
            backend=SftpBackend(connection=conn, own_connection=own_connection),
            close_backend=own_connection,
            used_sftp=True,
        )

    runner = SSHShellRunner(conn, timeout=timeout)
    return BackendChoice(
        backend=ScpShellBackend(runner, SSHScpProvider(conn), timeout=timeout),
        close_backend=False,
        used_sftp=False,
    )


__all__ = [
    "BUSYBOX_STAT_FMT",
    "GNU_STAT_FMT",
    "PROBE_BUSYBOX",
    "PROBE_GNU",
    "PROBE_LS",
    "SERVER_KEY_ALGS",
    "SFTP_SUBSYSTEM_TIMEOUT",
    "BackendChoice",
    "HostKeyStore",
    "ParsedStat",
    "SSHScpProvider",
    "SSHShellRunner",
    "ScpShellBackend",
    "SftpBackend",
    "build_connect_kwargs",
    "build_ls_command",
    "build_ls_la_command",
    "build_readlink_command",
    "build_remote_backend",
    "build_stat_command",
    "build_test_dir_command",
    "connect_with_tofu",
    "default_config_dir",
    "default_known_hosts_path",
    "host_expr",
    "migrate_legacy_known_hosts",
    "parse_busybox_stat_line",
    "parse_gnu_stat_line",
    "parse_ls_la_line",
    "sftp_attrs_to_info",
    "translate_connect_error",
]
