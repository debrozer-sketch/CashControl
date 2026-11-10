"""Kernel-SFTP для потребителей Python (срез 3в).

Транспорт SFTP — ядро (cashcore.SftpBridge); фасад тонкий: connect через
asyncio.to_thread, ошибки ядра (теги RuntimeError) → типизированные
исключения file_manager, передачи — под сторожем неактивности с
доставкой прогресса из poll_progress() и отменой через cancel().

Dual-транспорт (до среза 3г): SFTP ядра там, где подсистема есть
(Ubuntu/openssh); dropbear/TinyCore — прежние Python-пути
(asyncssh dial + ScpShellBackend).
"""

from __future__ import annotations

import asyncio
import contextlib
import logging
import time
from pathlib import Path
from typing import TYPE_CHECKING

from cashcontrol.core.native import cashcore

if TYPE_CHECKING:
    from collections.abc import Callable

    from cashcontrol.builtin.file_manager.models import (
        ProgressCallback,
        RemoteFileInfo,
        TransferOptions,
    )

logger = logging.getLogger("cashcontrol.core.sftp")

# Паритет SFTP_SUBSYSTEM_TIMEOUT / TRANSFER_STALL_TIMEOUT.
SFTP_STALL_TIMEOUT = 60.0
TRANSFER_POLL_INTERVAL = 1.0


def make_kernel_session(
    host: str,
    port: int,
    username: str,
    password: str | None,
    known_hosts_path: str,
    connect_timeout: float = 15.0,
    keepalive: float = 15.0,
):
    """Kernel SshSession с TOFU-вратами для фоновых соединений.

    Ключ хоста к этому моменту уже в known_hosts (основная сессия
    подключалась): решаются только «trusted» и «changed» (отказ).
    """
    bridge = cashcore.SshSession(
        host,
        known_hosts_path,
        port=port,
        username=username,
        connect_timeout_s=connect_timeout,
        keepalive_s=keepalive,
    )
    bridge.set_hostkey_handler(_hostkey_gate)
    return bridge


def _hostkey_gate(
    decision: str,
    expected: str | None,
    algorithm: str,
    bits: int,
    fingerprint: str,
) -> tuple[bool, bool]:
    """Врата для фоновых соединений: worker-поток ядра.

    First-use здесь не должен встречаться (ключ уже записан основной
    сессией), поэтому решение принимается без диалога; changed — отказ.
    """
    if decision == "changed":
        logger.warning(
            "TOFU: ключ хоста изменился (%s %s, был %s) — отклонено",
            algorithm, fingerprint, expected,
        )
        return False, False
    return True, False


def _tag(exc: RuntimeError) -> str:
    return str(exc).split(":", 1)[0]


class KernelSftpBackend:
    """RemoteFsBackend поверх kernel SftpBridge (dual-mode срез 3в)."""

    name = "sftp"

    def __init__(self, sftp_bridge, *, ssh_session=None, host: str = "") -> None:
        self._sftp = sftp_bridge
        self._ssh = ssh_session  # для chown c именами (exec id -u/-g)
        self._host = host

    # ---- метаданные ----

    async def list_dir(self, path: str) -> list[RemoteFileInfo]:
        from cashcontrol.builtin.file_manager.models import (
            FileKind,
            RemoteFileInfo,
            join_remote,
        )

        entries = await asyncio.to_thread(self._sftp.list_dir, path)
        result: list[RemoteFileInfo] = []
        for e in entries:
            full = join_remote(path, e["name"])
            kind = FileKind.OTHER
            if e["is_dir"]:
                kind = FileKind.DIRECTORY
            elif e["is_symlink"]:
                kind = FileKind.SYMLINK
            elif e.get("permissions") is not None and (e["permissions"] & 0o170000) == 0o100000:
                kind = FileKind.FILE
            mtime = e.get("mtime")
            from datetime import UTC, datetime

            result.append(
                RemoteFileInfo(
                    path=full,
                    name=e["name"],
                    kind=kind,
                    size=e.get("size"),
                    modified_at=(
                        datetime.fromtimestamp(mtime, tz=UTC).replace(tzinfo=None)
                        if mtime
                        else None
                    ),
                    mode=e.get("permissions"),
                    owner=None,
                    group=None,
                    hidden=e["name"].startswith("."),
                )
            )
        return result

    async def stat(self, path: str) -> RemoteFileInfo:
        from cashcontrol.builtin.file_manager.models import (
            basename_remote,
        )

        try:
            meta = await asyncio.to_thread(self._sftp.stat, path)
        except RuntimeError as exc:
            raise _translate_tag(exc, path) from exc
        kind = "dir" if meta["is_dir"] else ("link" if meta["is_symlink"] else "file")

        mtime = meta.get("mtime")
        return _info_from_meta(
            path,
            basename_remote(path),
            size=meta.get("size"),
            mtime=mtime,
            permissions=meta.get("permissions"),
            kind=kind,
        )

    async def mkdir(self, path: str, mode: int | None = None) -> None:
        try:
            await asyncio.to_thread(self._sftp.mkdir, path, mode)
        except RuntimeError as exc:
            raise _translate_tag(exc, path) from exc

    async def rename(self, source: str, destination: str) -> None:
        try:
            await asyncio.to_thread(self._sftp.rename, source, destination)
        except RuntimeError as exc:
            raise _translate_tag(exc, source) from exc

    async def remove(self, path: str, recursive: bool = False) -> None:
        from cashcontrol.builtin.file_manager.models import (
            RemotePermissionError,
            join_remote,
        )

        try:
            meta = await asyncio.to_thread(self._sftp.stat, path)
        except RuntimeError as exc:
            raise _translate_tag(exc, path) from exc
        if meta["is_dir"]:
            if not recursive:
                raise RemotePermissionError(
                    f"{path} is a directory; delete recursively?"
                )
            for entry in await self.list_dir(path):
                await self.remove(join_remote(path, entry.name), recursive=True)
            try:
                await asyncio.to_thread(self._sftp.rmdir, path)
            except RuntimeError as exc:
                raise _translate_tag(exc, path) from exc
        else:
            try:
                await asyncio.to_thread(self._sftp.remove, path)
            except RuntimeError as exc:
                raise _translate_tag(exc, path) from exc

    async def chmod(self, path: str, mode: int) -> None:
        try:
            await asyncio.to_thread(self._sftp.chmod, path, mode & 0o7777)
        except RuntimeError as exc:
            raise _translate_tag(exc, path) from exc

    async def chown(
        self,
        path: str,
        owner: str | None = None,
        group: str | None = None,
    ) -> None:
        uid = await self._resolve_id(owner, passwd=True) if owner is not None else None
        gid = await self._resolve_id(group, passwd=False) if group is not None else None
        try:
            await asyncio.to_thread(self._sftp.chown, path, uid, gid)
        except RuntimeError as exc:
            raise _translate_tag(exc, path) from exc

    async def _resolve_id(self, name: str, *, passwd: bool = True) -> int | None:
        """Имя → id через exec (пароль сессии уже проверен)."""
        if name.isdigit():
            return int(name)
        if self._ssh is None:
            from cashcontrol.builtin.file_manager.models import RemoteFilesError

            raise RemoteFilesError(
                f"Не удалось определить id для «{name}»: нет SSH-сессии"
            )
        flag = "u" if passwd else "g"
        result = await asyncio.to_thread(
            self._ssh.execute, f"id -{flag} {name}", 10.0
        )
        stdout = (result.get("stdout") or "").strip() if isinstance(result, dict) else str(result or "").strip()
        try:
            return int(stdout)
        except ValueError as exc:
            from cashcontrol.builtin.file_manager.models import RemoteFilesError

            raise RemoteFilesError(
                f"Не удалось определить id для «{name}»: {stdout!r}"
            ) from exc

    # ---- чтение/запись ----

    async def read_file(self, path: str, max_bytes: int = 10 * 1024 * 1024) -> bytes:
        try:
            return await asyncio.to_thread(self._sftp.read_file, path, max_bytes)
        except RuntimeError as exc:
            raise _translate_tag(exc, path) from exc

    async def write_file_atomic(
        self, path: str, data: bytes, mode: int | None = None
    ) -> None:
        try:
            await asyncio.to_thread(self._sftp.write_file_atomic, path, data, mode)
        except RuntimeError as exc:
            raise _translate_tag(exc, path) from exc

    # ---- передачи ----

    async def upload(
        self,
        local: Path,
        remote: str,
        options: TransferOptions,
        progress: ProgressCallback | None = None,
    ) -> None:
        local = Path(local)
        tags = {"preserve_mtime": bool(options.preserve_mtime)}
        if local.is_dir():
            from cashcontrol.builtin.file_manager.models import RemotePermissionError

            raise RemotePermissionError(
                f"{local} is a directory; recursion is required"
            )
        await guarded_kernel_transfer(
            lambda: asyncio.to_thread(self._sftp.upload, local, remote, tags),
            poll=self._sftp.poll_progress,
            cancel=lambda: self._sftp.cancel(),
            src_dst=(str(local), remote),
            progress=progress,
        )

    async def download(
        self,
        remote: str,
        local: Path,
        options: TransferOptions,
        progress: ProgressCallback | None = None,
    ) -> None:
        import os
        import secrets

        local = Path(local)

        if not options.atomic:
            await guarded_kernel_transfer(
                lambda: asyncio.to_thread(self._sftp.download, remote, local),
                poll=self._sftp.poll_progress,
                cancel=self._sftp.cancel,
                src_dst=(remote, str(local)),
                progress=progress,
            )
            return

        temp = f"{local}{options.temp_suffix}-{secrets.token_hex(4)}"
        try:
            await guarded_kernel_transfer(
                lambda: asyncio.to_thread(self._sftp.download, remote, Path(temp)),
                poll=self._sftp.poll_progress,
                cancel=self._sftp.cancel,
                src_dst=(remote, temp),
                progress=progress,
            )
            os.replace(temp, local)
        except BaseException:
            with _suppress(OSError):
                os.remove(temp)
            raise

    # ---- отмена ----

    async def cancel(self) -> None:
        """Прервать активную передачу (очередь TransferQueue, close окна)."""
        await asyncio.to_thread(self._sftp.cancel)

    async def close(self) -> None:
        with _suppress(Exception):
            await asyncio.to_thread(self._sftp.close)


def _translate_tag(exc: RuntimeError, path: str) -> Exception:
    """Тег ядра → типизированная ошибка file_manager (паритет
    _translate_op_error)."""
    from cashcontrol.builtin.file_manager.models import (
        RemoteConnectionError,
        RemoteFilesError,
        RemoteNotFoundError,
        RemotePermissionError,
        UnsupportedByBackendError,
    )

    tag = _tag(exc)
    text = str(exc)
    if tag == "sftp_not_found":
        return RemoteNotFoundError(f"{path}: no such file")
    if tag == "sftp_permission":
        return RemotePermissionError(text)
    if tag == "sftp_no_subsystem":
        return UnsupportedByBackendError(
            "SFTP-подсистема недоступна на удалённой машине; "
            "попробуйте протокол «scp»"
        )
    if tag in ("sftp_not_connected", "transport", "aborted"):
        return RemoteConnectionError(text)
    return RemoteFilesError(text)


async def guarded_kernel_transfer(
    transfer_factory: Callable[[], asyncio.Future],
    *,
    poll: Callable[[], list[dict]],
    cancel: Callable[[], None],
    src_dst: tuple[str, str],
    progress: ProgressCallback | None = None,
    stall_timeout: float = SFTP_STALL_TIMEOUT,
) -> None:
    """Kernel-передача под сторожем неактивности.

    Передача идёт в worker-потоке (to_thread); прогресс вычитывается
    poll() раз в секунду и доставляется колбэку вызывающего (паритет
    progress_handler asyncssh). Пауза дольше stall_timeout → kernel
    cancel() + TimeoutError. Внешняя отмена (CancelledError от
    TransferQueue) → cancel() ядра, проброс как есть; недокачанный
    temp зачищает ядро.
    """
    task = asyncio.ensure_future(transfer_factory())
    loop = asyncio.get_running_loop()
    last_activity = time.monotonic()
    last_transferred = 0
    src, dst = src_dst
    try:
        while True:
            done, _ = await asyncio.wait({task}, timeout=TRANSFER_POLL_INTERVAL)
            if done:
                await task
                return
            now = loop.time()
            events = poll()
            if events:
                last = events[-1]
                transferred = int(last.get("transferred") or 0)
                if transferred != last_transferred:
                    last_transferred = transferred
                    last_activity = now
                    if progress is not None:
                        progress(src, dst, transferred, int(last.get("total") or 0))
            if now - last_activity > stall_timeout:
                with _suppress(Exception):
                    cancel()
                raise TimeoutError(
                    f"Kernel SFTP transfer stalled: no progress for "
                    f"{stall_timeout}s"
                )
    except BaseException:
        if not task.done():
            task.cancel()
            with _suppress(BaseException):
                await asyncio.wait({task}, timeout=5.0)
        raise


def _suppress(*args):
    return contextlib.suppress(*args)


def _info_from_meta(path, name, *, size, mtime, permissions, kind):
    from datetime import UTC, datetime

    from cashcontrol.builtin.file_manager.models import FileKind, RemoteFileInfo

    kind_map = {
        "dir": FileKind.DIRECTORY,
        "link": FileKind.SYMLINK,
        "file": FileKind.FILE,
    }
    return RemoteFileInfo(
        path=path,
        name=name,
        kind=kind_map.get(kind, FileKind.OTHER),
        size=size,
        modified_at=(
            datetime.fromtimestamp(mtime, tz=UTC).replace(tzinfo=None)
            if mtime
            else None
        ),
        mode=permissions,
        owner=None,
        group=None,
        hidden=name.startswith("."),
    )


