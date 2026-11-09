"""SFTP-бэкенд на asyncssh: основной высокоточный транспорт."""

from __future__ import annotations

import asyncio
import errno
import logging
import os
import secrets
import stat as _stat
from contextlib import suppress
from datetime import UTC, datetime
from pathlib import Path
from typing import TYPE_CHECKING, Any

import asyncssh

from cashcontrol.builtin.file_manager.models import (
    FileKind,
    RemoteConnectionError,
    RemoteFileInfo,
    RemoteFilesError,
    RemoteNotFoundError,
    RemotePermissionError,
    TransferOptions,
    basename_remote,
    escape_sh,
    join_remote,
)
from cashcontrol.builtin.file_manager.ssh_connect import connect_with_tofu

if TYPE_CHECKING:
    from cashcontrol.builtin.file_manager.models import ProgressCallback

logger = logging.getLogger("cashcontrol.builtin.file_manager.sftp")

# How long to wait for the SFTP subsystem handshake before falling back to SCP.
SFTP_SUBSYSTEM_TIMEOUT = 10.0

# Сторож неактивности SFTP-передачи: при молчаливом обрыве сети sftp.put/get
# не получает ни данных, ни ошибки и висит вечно. Ограничивается не вся
# передача, а отсутствие прогресса: большой файл по медленному каналу имеет
# сколько угодно времени, пока блоки реально идут. Значения согласованы
# с core/ssh.py (TRANSFER_STALL_TIMEOUT).
SFTP_STALL_TIMEOUT = 60.0
SFTP_POLL_INTERVAL = 1.0


async def _guarded_sftp_transfer(
    coro_factory: Any,
    progress: ProgressCallback | None = None,
    stall_timeout: float = SFTP_STALL_TIMEOUT,
) -> None:
    """SFTP-передача под сторожем неактивности.

    coro_factory(progress_handler) возвращает корутину sftp.put/get с
    вживлённым обработчиком прогресса; сторож сбрасывает счётчик
    активности на каждом переданном блоке и зовёт обработчик вызывающего.
    Пауза дольше stall_timeout означает мёртвый канал: задача отменяется,
    навсегда зависшая передача становится ошибкой. Отмена самой передачей
    (CancelledError от снаружи) проходит через тот же путь очистки и
    пробрасывается дальше как есть.
    """
    import time as _time

    last_activity = {"t": _time.monotonic()}

    def _handler(src: str, dst: str, copied: int, total: int) -> None:
        last_activity["t"] = _time.monotonic()
        if progress is not None:
            progress(src, dst, int(copied), int(total))

    task = asyncio.ensure_future(coro_factory(_handler))
    loop = asyncio.get_running_loop()
    try:
        while True:
            done, _ = await asyncio.wait({task}, timeout=SFTP_POLL_INTERVAL)
            if done:
                await task
                return
            now = loop.time()
            if (
                stall_timeout is not None
                and now - last_activity["t"] > stall_timeout
            ):
                raise TimeoutError(
                    f"SFTP transfer stalled: no progress for {stall_timeout}s"
                )
    except BaseException:
        if not task.done():
            task.cancel()
            with suppress(BaseException):
                await asyncio.wait({task}, timeout=5.0)
        raise


def sftp_attrs_to_info(path: str, name: str, attrs: Any) -> RemoteFileInfo:
    """Convert an asyncssh SFTPAttr report into a RemoteFileInfo."""
    permissions = int(attrs.permissions) if getattr(attrs, "permissions", None) else None
    kind = FileKind.OTHER
    if mode := permissions:
        if _stat.S_ISLNK(mode):
            kind = FileKind.SYMLINK
        elif _stat.S_ISDIR(mode):
            kind = FileKind.DIRECTORY
        elif _stat.S_ISREG(mode):
            kind = FileKind.FILE

    mtime = getattr(attrs, "mtime", None)
    modified_at = datetime.fromtimestamp(mtime, tz=UTC).replace(tzinfo=None) if mtime else None
    size = getattr(attrs, "size", None)
    uid = getattr(attrs, "uid", None)
    gid = getattr(attrs, "gid", None)
    return RemoteFileInfo(
        path=path,
        name=name,
        kind=kind,
        size=size,
        modified_at=modified_at,
        mode=permissions,
        owner=str(uid) if uid is not None else None,
        group=str(gid) if gid is not None else None,
        hidden=name.startswith("."),
    )


def _translate_op_error(exc: BaseException) -> RemoteFilesError:
    if isinstance(exc, RemoteFilesError):
        return exc
    code = getattr(exc, "code", None)
    if code == asyncssh.sftp.FX_NO_SUCH_FILE:
        return RemoteNotFoundError(str(exc))
    if code == asyncssh.sftp.FX_PERMISSION_DENIED:
        return RemotePermissionError(str(exc))
    if code in (asyncssh.sftp.FX_OP_UNSUPPORTED, asyncssh.sftp.FX_FAILURE):
        return RemoteFilesError(str(exc))
    if isinstance(exc, OSError):
        err_code = getattr(exc, "errno", None)
        if err_code in (errno.ENOENT, errno.ENOTDIR):
            return RemoteNotFoundError(str(exc))
        if err_code in (errno.EACCES, errno.EPERM):
            return RemotePermissionError(str(exc))
    return RemoteFilesError(str(exc))


async def _sftp_rename_overwrite(sftp, old: str, new: str) -> None:
    """Replace ``new`` with ``old`` over SFTP.

    Обычный SFTPv3 ``SSH_FXP_RENAME`` НЕ перезаписывает существующий файл —
    серверы без posix-rename (asyncssh SFTPServer, dropbear и т.п.) отвечают на
    такую перезапись FX_FAILURE, из-за чего сохранение в редакторе падало с
    "Failure". Пробуем расширение posix-rename (атомарно), а если оно не
    поддержано — удаляем цель и переименовываем заново (с проверками, чтобы
    не потерять оригинал при сбое).
    """
    first = None
    try:
        await sftp.posix_rename(old, new)
        return
    except (OSError, asyncssh.Error) as exc:
        first = exc
    assert first is not None

    # posix-rename недоступен: убеждаемся, что и источник, и цель существуют,
    # и что цель — обычный файл, прежде чем её удалять.
    try:
        await sftp.lstat(old)
    except (OSError, asyncssh.Error):
        raise first from None  # источника нет — настоящая ошибка, не политика перезаписи
    try:
        attrs = await sftp.lstat(new)
    except (OSError, asyncssh.Error):
        raise first from None  # цели нет — rename обязан был пройти, пробрасываем исходную ошибку
    if _stat.S_ISDIR(attrs.permissions):
        raise RemoteFilesError(f"{new} is a directory and cannot be replaced") from first
    await sftp.remove(new)
    await sftp.rename(old, new)


class SftpBackend:
    """RemoteFsBackend implementation over asyncssh's SFTP subsystem."""

    name = "sftp"

    def __init__(
        self,
        host: str = "",
        port: int = 22,
        username: str = "root",
        password: str | None = None,
        key_file: str | None = None,
        known_hosts_path: str | Path | None = None,
        connection: asyncssh.SSHClientConnection | None = None,
        own_connection: bool = False,
        timeout: float = 15.0,
    ) -> None:
        self._host = host
        self._port = port
        self._username = username
        self._password = password
        self._key_file = key_file
        self._timeout = timeout
        self._known_hosts_path = known_hosts_path
        self._conn = connection
        self._own_connection = own_connection
        self._sftp: asyncssh.SFTPClient | None = None

    async def connect(self) -> None:
        if self._conn is not None and not self._conn.is_closed():
            return
        self._conn = await connect_with_tofu(
            host=self._host,
            port=self._port,
            username=self._username,
            password=self._password,
            key_file=self._key_file,
            known_hosts=self._known_hosts_path,
            timeout=self._timeout,
        )
        self._own_connection = True

    async def _ensure_sftp(self) -> asyncssh.SFTPClient:
        await self.connect()
        if self._sftp is None:
            assert self._conn is not None
            logger.info("Запрашиваем SFTP-подсистему на %s…", self._host or self._conn.get_extra_info("peername"))
            try:
                self._sftp = await asyncio.wait_for(
                    self._conn.start_sftp_client(), SFTP_SUBSYSTEM_TIMEOUT
                )
            except (TimeoutError, OSError, asyncssh.Error) as exc:
                logger.warning("SFTP-подсистема недоступна: %s", exc, exc_info=True)
                raise RemoteConnectionError(
                    "SFTP-подсистема недоступна на удалённой машине; попробуйте протокол «scp»"
                ) from exc
            logger.info("SFTP-подсистема готова")
        return self._sftp

    async def close(self) -> None:
        if self._sftp is not None:
            self._sftp.exit()
            self._sftp = None
        if self._own_connection and self._conn is not None and not self._conn.is_closed():
            self._conn.close()
            self._conn = None

    async def list_dir(self, path: str) -> list[RemoteFileInfo]:
        sftp = await self._ensure_sftp()
        try:
            names = await sftp.listdir(path)
        except (OSError, asyncssh.Error) as exc:
            raise _translate_op_error(exc) from exc
        entries: list[RemoteFileInfo] = []
        for name in names:
            full = join_remote(path, name)
            try:
                attrs = await sftp.lstat(full)
                entries.append(sftp_attrs_to_info(full, name, attrs))
            except (OSError, asyncssh.Error):
                entries.append(
                    RemoteFileInfo(path=full, name=name, kind=FileKind.OTHER, hidden=name.startswith("."))
                )
        return entries

    async def stat(self, path: str) -> RemoteFileInfo:
        sftp = await self._ensure_sftp()
        try:
            attrs = await sftp.lstat(path)
        except (OSError, asyncssh.Error) as exc:
            raise _translate_op_error(exc) from exc
        return sftp_attrs_to_info(path, basename_remote(path), attrs)

    async def mkdir(self, path: str, mode: int | None = None) -> None:
        sftp = await self._ensure_sftp()
        try:
            await sftp.mkdir(path, mode=mode or 0o755)
        except (OSError, asyncssh.Error) as exc:
            raise _translate_op_error(exc) from exc

    async def rename(self, source: str, destination: str) -> None:
        sftp = await self._ensure_sftp()
        try:
            await sftp.rename(source, destination)
        except (OSError, asyncssh.Error) as exc:
            raise _translate_op_error(exc) from exc

    async def remove(self, path: str, recursive: bool = False) -> None:
        sftp = await self._ensure_sftp()
        try:
            attrs = await sftp.lstat(path)
        except (OSError, asyncssh.Error) as exc:
            raise _translate_op_error(exc) from exc
        if _stat.S_ISDIR(attrs.permissions):
            if not recursive:
                raise RemotePermissionError(f"{path} is a directory; delete recursively?")
            for name in await sftp.listdir(path):
                await self.remove(join_remote(path, name), recursive=True)
            await sftp.rmdir(path)
        else:
            await sftp.remove(path)

    async def chmod(self, path: str, mode: int) -> None:
        sftp = await self._ensure_sftp()
        try:
            await sftp.chmod(path, mode & 0o7777)
        except (OSError, asyncssh.Error) as exc:
            raise _translate_op_error(exc) from exc

    async def chown(
        self,
        path: str,
        owner: str | None = None,
        group: str | None = None,
    ) -> None:
        sftp = await self._ensure_sftp()
        uid = await self._resolve_id(owner, passwd=True) if owner is not None else None
        gid = await self._resolve_id(group, passwd=False) if group is not None else None
        try:
            await sftp.chown(path, uid=uid, gid=gid)
        except (OSError, asyncssh.Error) as exc:
            raise _translate_op_error(exc) from exc

    async def _resolve_id(self, name: str, *, passwd: bool = True) -> int | None:
        """Map an owner/group name to a numeric id via a one-shot shell command."""
        if name.isdigit():
            return int(name)
        assert self._conn is not None
        flag = "u" if passwd else "g"
        proc = await self._conn.run(f"id -{flag} {escape_sh(name)}")
        if proc is None or not proc.stdout:
            raise RemoteFilesError(f"Не удалось определить id для «{name}»")
        try:
            return int(proc.stdout)
        except ValueError as exc:
            raise RemoteFilesError(f"Не удалось определить id для «{name}»: {proc.stdout!r}") from exc

    @staticmethod
    def _temp_name(path: str, options: TransferOptions) -> str:
        return f"{path}{options.temp_suffix}-{secrets.token_hex(4)}"

    async def upload(
        self,
        local: Path,
        remote: str,
        options: TransferOptions,
        progress: ProgressCallback | None = None,
    ) -> None:
        sftp = await self._ensure_sftp()
        local = Path(local)

        if local.is_dir():
            if not options.recursive:
                raise RemotePermissionError(f"{local} is a directory; recursion is required")
            await _guarded_sftp_transfer(
                lambda handler: sftp.put(
                    str(local), remote, recurse=True,
                    preserve=options.preserve_mtime, progress_handler=handler,
                ),
                progress,
            )
            return

        if options.atomic:
            temp = self._temp_name(remote, options)
            try:
                await _guarded_sftp_transfer(
                    lambda handler: sftp.put(
                        str(local), temp,
                        preserve=options.preserve_mtime, progress_handler=handler,
                    ),
                    progress,
                )
                await _sftp_rename_overwrite(sftp, temp, remote)
            except asyncio.CancelledError:
                # Отмена — не ошибка передачи: temp убрать, исключение
                # уходит дальше как есть (превращение в RemoteFilesError
                # ломало семантику отмены: задача считалась завершённой).
                with suppress(OSError, asyncssh.Error, asyncio.CancelledError):
                    await sftp.remove(temp)
                raise
            except (OSError, asyncssh.Error) as exc:
                with suppress(OSError, asyncssh.Error):
                    await sftp.remove(temp)
                raise _translate_op_error(exc) from exc
        else:
            await _guarded_sftp_transfer(
                lambda handler: sftp.put(
                    str(local), remote,
                    preserve=options.preserve_mtime, progress_handler=handler,
                ),
                progress,
            )

    async def download(
        self,
        remote: str,
        local: Path,
        options: TransferOptions,
        progress: ProgressCallback | None = None,
    ) -> None:
        sftp = await self._ensure_sftp()
        local = Path(local)

        attrs = await sftp.lstat(remote)
        if _stat.S_ISDIR(attrs.permissions):
            if not options.recursive:
                raise RemotePermissionError(f"{remote} is a directory; recursion is required")
            await _guarded_sftp_transfer(
                lambda handler: sftp.get(
                    remote, str(local), recurse=True,
                    preserve=options.preserve_mtime, progress_handler=handler,
                ),
                progress,
            )
            return

        if options.atomic:
            temp = self._temp_name(str(local), options)
            try:
                await _guarded_sftp_transfer(
                    lambda handler: sftp.get(
                        remote, temp,
                        preserve=options.preserve_mtime, progress_handler=handler,
                    ),
                    progress,
                )
                os.replace(temp, local)
            except asyncio.CancelledError:
                with suppress(OSError):
                    os.remove(temp)
                raise
            except (OSError, asyncssh.Error) as exc:
                with suppress(OSError):
                    os.remove(temp)
                raise _translate_op_error(exc) from exc
        else:
            await _guarded_sftp_transfer(
                lambda handler: sftp.get(
                    remote, str(local),
                    preserve=options.preserve_mtime, progress_handler=handler,
                ),
                progress,
            )

    async def read_file(self, path: str, max_bytes: int = 10 * 1024 * 1024) -> bytes:
        sftp = await self._ensure_sftp()
        try:
            async with sftp.open(path, "rb") as handle:
                data = await handle.read(max_bytes + 1)
        except (OSError, asyncssh.Error) as exc:
            raise _translate_op_error(exc) from exc
        if len(data) > max_bytes:
            raise RemoteFilesError(f"{path} exceeds the {max_bytes}-byte read limit")
        return bytes(data)

    async def write_file_atomic(self, path: str, data: bytes, mode: int | None = None) -> None:
        sftp = await self._ensure_sftp()
        temp = self._temp_name(path, TransferOptions())
        try:
            async with sftp.open(temp, "wb") as handle:
                await handle.write(data)
            if mode is not None:
                await sftp.chmod(temp, mode & 0o7777)
            await _sftp_rename_overwrite(sftp, temp, path)
        except asyncio.CancelledError:
            with suppress(OSError, asyncssh.Error, asyncio.CancelledError):
                await sftp.remove(temp)
            raise
        except (OSError, asyncssh.Error) as exc:
            with suppress(OSError, asyncssh.Error):
                await sftp.remove(temp)
            raise _translate_op_error(exc) from exc
