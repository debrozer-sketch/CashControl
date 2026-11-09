"""SCP + shell бэкенд: запасной транспорт для машин без SFTP-подсистемы.

Uses ``ls``/``stat`` primitives for listing (machine readable, LC_ALL=C) and a
ScpTransferProvider for file movement. ``read_file``/``write_file_atomic`` are
implemented through SCP round-trips to a temp file so the built-in editor works
even without SFTP.
"""

from __future__ import annotations

import asyncio
import logging
import os
import re
import secrets
import shlex
import tempfile
from contextlib import asynccontextmanager, suppress
from dataclasses import dataclass, replace
from datetime import datetime
from pathlib import Path
from typing import TYPE_CHECKING

import asyncssh

from cashcontrol.builtin.file_manager.models import (
    FileKind,
    RemoteFileInfo,
    RemoteFilesError,
    RemoteNotFoundError,
    RemotePermissionError,
    ShellResult,
    TransferOptions,
    UnsupportedByBackendError,
    basename_remote,
    escape_sh,
    join_remote,
    parent_remote,
)
from cashcontrol.builtin.file_manager.ssh_connect import connect_with_tofu

if TYPE_CHECKING:

    from cashcontrol.builtin.file_manager.models import (
        ProgressCallback,
        ScpTransferProvider,
        ShellRunner,
    )

logger = logging.getLogger("cashcontrol.builtin.file_manager.scp")


class SSHScpProvider:
    """SCP transfers.

    Normally they run over the same existing SSH connection. For servers like
    TinyCore/dropbear, which mangle an SSH connection once the interactive
    shell channel coexists with (or outlives) an scp session, pass
    ``connect_kwargs`` and each transfer will open its own short-lived
    connection with no other channels on it.

    The remote path is shell-quoted: asyncssh builds the ``scp -t <path>``
    command line itself, and a space in the name makes TinyCore report
    ``ambiguous target``. ``shlex.quote`` leaves ordinary paths untouched.
    """

    def __init__(
        self,
        conn: asyncssh.SSHClientConnection,
        connect_kwargs: dict[str, object] | None = None,
    ) -> None:
        self._conn = conn
        self._connect_kwargs = connect_kwargs

    @asynccontextmanager
    async def _session(self):
        if not self._connect_kwargs:
            yield self._conn
            return
        conn = await connect_with_tofu(**self._connect_kwargs)
        try:
            yield conn
        finally:
            conn.close()
            await conn.wait_closed()

    async def upload(self, local: str | Path, remote: str, preserve: bool = True) -> None:
        async with self._session() as conn:
            await asyncssh.scp(str(local), (conn, shlex.quote(remote)), preserve=preserve)

    async def download(self, remote: str, local: str | Path, preserve: bool = True) -> None:
        async with self._session() as conn:
            await asyncssh.scp((conn, shlex.quote(remote)), str(local), preserve=preserve)


GNU_STAT_FMT = "%F|%s|%Y|%a|%u|%g|%l"
BUSYBOX_STAT_FMT = "%s|%Y|%a|%u|%g"
PROBE_GNU = "LC_ALL=C stat -c '%F' /"
PROBE_BUSYBOX = f"stat -c '{BUSYBOX_STAT_FMT}' /"
PROBE_LS = "ls -la /"

_MONTH = {
    "jan": 1, "feb": 2, "mar": 3, "apr": 4, "may": 5, "jun": 6,
    "jul": 7, "aug": 8, "sep": 9, "oct": 10, "nov": 11, "dec": 12,
}

# ``ls -la``: <type><rwxrwxrwx> <n> <owner> <group> <size> <Mon> <dd> <HH:MM|YYYY> <name> …
_LS_LINE_RE = re.compile(
    r"^(?P<type>[dlbcps-])(?P<perms>[-rwxsStT]{9})\s+\d+\s+"
    r"(?P<owner>\S+)\s+(?P<group>\S+)\s+(?P<size>\d+)\s+"
    r"(?P<month>[A-Za-z]{3})\s+(?P<day>\d{1,2})\s+(?P<when>\d{1,2}:\d{2}|\d{4})\s+"
    r"(?P<name>.+)$"
)

_PERM_BITS = (0o400, 0o200, 0o100, 0o040, 0o020, 0o010, 0o004, 0o002, 0o001)
_SPECIAL_BITS = (0o4000, 0o2000, 0o1000)


def _err_text(result: ShellResult) -> str:
    """Combine stderr and a non-empty stdout for shell-failure diagnostics."""
    stderr = result.stderr.decode("utf-8", errors="replace")
    stdout = result.stdout.decode("utf-8", errors="replace")
    parts = [part.strip() for part in (stderr, stdout) if part.strip()]
    return "\n".join(parts) if parts else f"rc={result.exit_code}"


@dataclass(frozen=True)
class ParsedStat:
    kind: FileKind = FileKind.OTHER
    size: int | None = None
    mtime: int | None = None
    perms: int | None = None
    owner: str | None = None
    group: str | None = None
    link_target: str | None = None


def build_stat_command(path: str, gnu: bool) -> str:
    fmt = GNU_STAT_FMT if gnu else BUSYBOX_STAT_FMT
    prefix = "LC_ALL=C " if gnu else ""
    return f"{prefix}stat -c '{fmt}' {escape_sh(path)}"


def build_ls_command(path: str) -> str:
    return f"ls -1A {escape_sh(path)}"


def build_test_dir_command(path: str) -> str:
    return f"test -d {escape_sh(path)} && echo d || echo f"


def build_readlink_command(path: str) -> str:
    return f"readlink {escape_sh(path)} 2>/dev/null || true"


def build_ls_la_command(path: str) -> str:
    return f"ls -la {escape_sh(path)}"


def _ls_path(path: str) -> str:
    path = path.rstrip("/")
    return path + "/" if path else "/"


def _perms_from_ls(spec: str) -> int | None:
    if len(spec) != 9:
        return None
    value = 0
    for i, char in enumerate(spec):
        if char == "r" or char == "w" or char in "x":
            value |= _PERM_BITS[i]
        elif char == "s":
            value |= _PERM_BITS[i] | _SPECIAL_BITS[i // 3]
        elif char == "S":
            # setuid/setgid/bit-липучки БЕЗ бита выполнения (ls показывает
            # верхний регистр именно когда execute не выставлен)
            value |= _SPECIAL_BITS[i // 3]
        elif char == "t":
            value |= _PERM_BITS[i] | 0o1000
        elif char == "T":
            value |= 0o1000
    return value


def _kind_from_ls(spec_type: str) -> FileKind:
    if spec_type == "d":
        return FileKind.DIRECTORY
    if spec_type == "l":
        return FileKind.SYMLINK
    if spec_type == "-":
        return FileKind.FILE
    return FileKind.OTHER


def _parse_ls_timestamp(month: str, day: str, when: str) -> int | None:
    month_num = _MONTH.get(month[:3].lower())
    if month_num is None:
        return None
    try:
        day_num = int(day)
        if ":" in when:
            hour, minute = (int(part) for part in when.split(":"))
            now = datetime.now()
            stamp = datetime(now.year, month_num, day_num, hour, minute)
            if stamp > now:
                stamp = datetime(now.year - 1, month_num, day_num, hour, minute)
            return int(stamp.timestamp())
        return int(datetime(int(when), month_num, day_num).timestamp())
    except ValueError:
        return None


def parse_ls_la_line(line: str) -> tuple[ParsedStat, str, str | None]:
    """Parse one ``ls -la`` line into metadata plus the entry and link target."""
    match = _LS_LINE_RE.match(line.strip())
    if match is None:
        raise ValueError(f"Unexpected ls -la line: {line!r}")
    kind = _kind_from_ls(match.group("type"))
    name = match.group("name").strip()
    link_target: str | None = None
    if kind is FileKind.SYMLINK and " -> " in name:
        name, link_target = name.split(" -> ", 1)
        name = name.strip()
    size = int(match.group("size"))
    mtime = _parse_ls_timestamp(match.group("month"), match.group("day"), match.group("when"))
    parsed = ParsedStat(
        kind=kind,
        size=size,
        mtime=mtime,
        perms=_perms_from_ls(match.group("perms")),
        owner=match.group("owner") or None,
        group=match.group("group") or None,
        link_target=link_target,
    )
    return parsed, name, link_target


def _kind_from_gnu(token: str) -> FileKind:
    if token.startswith("directory"):
        return FileKind.DIRECTORY
    if token.startswith("symbolic link"):
        return FileKind.SYMLINK
    if token.startswith("regular"):
        return FileKind.FILE
    return FileKind.OTHER


def _full_mode(kind: FileKind, perms: int | None) -> int | None:
    if perms is None:
        return None
    base = perms & 0o7777
    type_bits = {
        FileKind.DIRECTORY: 0o040000,
        FileKind.SYMLINK: 0o120000,
        FileKind.FILE: 0o100000,
    }
    return base | type_bits.get(kind, 0)


def parse_gnu_stat_line(line: str) -> ParsedStat:
    """Parse ``%F|%s|%Y|%a|%u|%g|%l`` output into structured metadata."""
    fields = line.split("|")
    if len(fields) < 6:
        raise ValueError(f"Unexpected stat output: {line!r}")
    kind = _kind_from_gnu(fields[0])
    try:
        size = int(fields[1]) if fields[1] else None
        mtime = int(float(fields[2])) if fields[2] else None
        perms = int(fields[3], 8) if fields[3] else None
    except ValueError as exc:
        raise ValueError(f"Unexpected stat output: {line!r}") from exc
    return ParsedStat(
        kind=kind,
        size=size,
        mtime=mtime,
        perms=perms,
        owner=fields[4] or None,
        group=fields[5] or None,
        link_target=fields[6] if len(fields) > 6 and fields[6] else None,
    )


def parse_busybox_stat_line(line: str) -> ParsedStat:
    """Parse ``%s|%Y|%a|%u|%g`` output (kind resolved separately)."""
    fields = line.split("|")
    if len(fields) < 3:
        raise ValueError(f"Unexpected stat output: {line!r}")
    try:
        size = int(fields[0]) if fields[0] else None
        mtime = int(float(fields[1])) if fields[1] else None
        perms = int(fields[2], 8) if fields[2] else None
    except ValueError as exc:
        raise ValueError(f"Unexpected stat output: {line!r}") from exc
    return ParsedStat(
        size=size,
        mtime=mtime,
        perms=perms,
        owner=fields[3] if len(fields) > 3 and fields[3] else None,
        group=fields[4] if len(fields) > 4 and fields[4] else None,
    )


def _info_from_parsed(
    parsed: ParsedStat,
    *,
    path: str,
    name: str,
) -> RemoteFileInfo:
    full_mode = _full_mode(parsed.kind, parsed.perms)
    modified_at = datetime.fromtimestamp(parsed.mtime) if parsed.mtime is not None else None
    return RemoteFileInfo(
        path=path,
        name=name,
        kind=parsed.kind,
        size=parsed.size,
        modified_at=modified_at,
        mode=full_mode,
        owner=parsed.owner,
        group=parsed.group,
        link_target=parsed.link_target,
        hidden=name.startswith("."),
    )


class ScpShellBackend:
    """RemoteFsBackend implementation over shell primitives + SCP transfers."""

    name = "scp"

    def __init__(
        self,
        runner: ShellRunner,
        scp: ScpTransferProvider | None = None,
        timeout: float | None = None,
    ) -> None:
        self._runner = runner
        self._scp = scp
        self._timeout = timeout
        self._mode: str | None = None  # "gnu" | "busybox" | "ls"
        self._has_readlink: bool = True

    async def connect(self) -> None:
        pass

    async def close(self) -> None:
        pass

    async def _run(self, command: str, timeout: float | None = None) -> ShellResult:
        return await self._runner.run(command, timeout=timeout if timeout is not None else self._timeout)

    async def _dir_kind(self, kind: FileKind, path: str) -> FileKind:
        if kind is not FileKind.SYMLINK:
            return kind
        result = await self._run(build_test_dir_command(path))
        if result.ok and result.stdout.strip() == b"d":
            return FileKind.DIRECTORY
        return kind

    async def _probe(self) -> None:
        if self._mode is not None:
            return
        gnu_probe = await self._run(PROBE_GNU)
        if gnu_probe.ok and gnu_probe.stdout.strip() == b"directory":
            self._mode = "gnu"
            return
        busybox_probe = await self._run(PROBE_BUSYBOX)
        if busybox_probe.ok and busybox_probe.stdout.strip():
            self._mode = "busybox"
            readlink_probe = await self._run("command -v readlink")
            self._has_readlink = readlink_probe.ok
            return
        ls_probe = await self._run(PROBE_LS)
        if ls_probe.ok and b"total" in ls_probe.stdout:
            self._mode = "ls"
            return
        raise UnsupportedByBackendError(
            "На удалённом хосте нет ни stat, ни рабочего ls; список файлов недоступен"
        )

    @staticmethod
    def _map_ls_error(path: str, result: ShellResult) -> RemoteFilesError:
        text = _err_text(result)
        if "No such file" in text:
            return RemoteNotFoundError(f"{path}: {text}")
        if "Permission" in text:
            return RemotePermissionError(f"{path}: {text}")
        return RemoteFilesError(f"{path}: {text}")

    async def list_dir(self, path: str) -> list[RemoteFileInfo]:
        await self._probe()
        if self._mode == "ls":
            return await self._list_dir_via_ls(path)
        result = await self._run(build_ls_command(_ls_path(path)))
        if not result.ok:
            raise self._map_ls_error(path, result)
        names = [n for n in result.stdout.decode("utf-8", errors="replace").splitlines() if n]
        entries: list[RemoteFileInfo] = []
        for name in names:
            full = join_remote(path, name)
            try:
                entries.append(await self._stat_entry(full))
            except RemoteNotFoundError:
                continue
        return entries

    async def _list_dir_via_ls(self, path: str) -> list[RemoteFileInfo]:
        result = await self._run(build_ls_la_command(_ls_path(path)))
        if not result.ok:
            raise self._map_ls_error(path, result)
        entries: list[RemoteFileInfo] = []
        for line in result.stdout.decode("utf-8", errors="replace").splitlines():
            stripped = line.strip()
            if not stripped or stripped.startswith("total ") or stripped == "total":
                continue
            try:
                parsed, name, _ = parse_ls_la_line(stripped)
            except ValueError:
                continue
            if name in (".", "..", "./", "../"):
                continue
            name = name.rstrip("/")
            full = join_remote(path, name)
            parsed = replace(parsed, kind=await self._dir_kind(parsed.kind, full))
            entries.append(_info_from_parsed(parsed, path=full, name=name))
        return entries

    async def _stat_entry(self, path: str) -> RemoteFileInfo:
        await self._probe()
        name = basename_remote(path)
        if self._mode == "ls":
            return await self._stat_via_ls(path, name)
        result = await self._run(build_stat_command(path, gnu=self._mode == "gnu"))
        if not result.ok:
            text = _err_text(result)
            if "No such file" in text:
                raise RemoteNotFoundError(path)
            if "Permission" in text:
                raise RemotePermissionError(path)
            raise RemoteFilesError(f"{path}: {text}")
        line = result.stdout.decode("utf-8", errors="replace").strip()
        if self._mode == "gnu":
            parsed = parse_gnu_stat_line(line)
            parsed = replace(parsed, kind=await self._dir_kind(parsed.kind, path))
        else:
            parsed = parse_busybox_stat_line(line)
            kind = FileKind.FILE
            link_target: str | None = None
            if self._has_readlink:
                readlink = await self._run(build_readlink_command(path))
                if readlink.ok and readlink.stdout.strip():
                    link_target = readlink.stdout.decode("utf-8", errors="replace").strip()
                    kind = FileKind.SYMLINK
            if kind is FileKind.SYMLINK or link_target is None:
                test_dir = await self._run(build_test_dir_command(path))
                if test_dir.ok and test_dir.stdout.strip() == b"d":
                    kind = FileKind.DIRECTORY
            parsed = ParsedStat(
                kind=kind,
                size=parsed.size,
                mtime=parsed.mtime,
                perms=parsed.perms,
                owner=parsed.owner,
                group=parsed.group,
                link_target=link_target,
            )
        return _info_from_parsed(parsed, path=path, name=name)

    async def _stat_via_ls(self, path: str, name: str) -> RemoteFileInfo:
        if path == "/":
            return RemoteFileInfo(path="/", name="/", kind=FileKind.DIRECTORY, hidden=False)
        parent = parent_remote(path)
        result = await self._run(build_ls_la_command(_ls_path(parent)))
        if not result.ok:
            raise self._map_ls_error(path, result)
        for line in result.stdout.decode("utf-8", errors="replace").splitlines():
            stripped = line.strip()
            if not stripped or stripped.startswith("total "):
                continue
            try:
                parsed, entry_name, _ = parse_ls_la_line(stripped)
            except ValueError:
                continue
            if entry_name in (".", "..", "./", "../"):
                continue
            if entry_name.rstrip("/") == name:
                parsed = replace(parsed, kind=await self._dir_kind(parsed.kind, path))
                return _info_from_parsed(parsed, path=path, name=name)
        raise RemoteNotFoundError(path)

    async def stat(self, path: str) -> RemoteFileInfo:
        return await self._stat_entry(path)

    async def mkdir(self, path: str, mode: int | None = None) -> None:
        if mode is not None:
            mask = mode & 0o7777
            result = await self._run(f"mkdir -m {oct(mask)} -p {escape_sh(path)}")
        else:
            result = await self._run(f"mkdir -p {escape_sh(path)}")
        if not result.ok:
            raise RemoteFilesError(f"mkdir {path}: {_err_text(result)}")

    async def rename(self, source: str, destination: str) -> None:
        result = await self._run(f"mv {escape_sh(source)} {escape_sh(destination)}")
        if not result.ok:
            text = _err_text(result)
            if "No such file" in text:
                raise RemoteNotFoundError(source)
            raise RemoteFilesError(f"mv {source}: {text}")

    async def remove(self, path: str, recursive: bool = False) -> None:
        info = await self.stat(path)
        if info.kind == FileKind.DIRECTORY and not recursive:
            raise RemotePermissionError(f"{path} is a directory; delete recursively?")
        if info.kind == FileKind.DIRECTORY or not info.is_file:
            result = await self._run(f"rm -rf {escape_sh(path)}")
        else:
            result = await self._run(f"rm -f {escape_sh(path)}")
        if not result.ok:
            raise RemoteFilesError(f"rm {path}: {_err_text(result)}")

    async def chmod(self, path: str, mode: int) -> None:
        result = await self._run(f"chmod {oct(mode & 0o7777)} {escape_sh(path)}")
        if not result.ok:
            raise RemoteFilesError(f"chmod {path}: {_err_text(result)}")

    async def chown(
        self,
        path: str,
        owner: str | None = None,
        group: str | None = None,
    ) -> None:
        target = ""
        if owner is not None or group is not None:
            target = f"{owner or ''}:{group or ''}"
        result = await self._run(f"chown {escape_sh(target)} {escape_sh(path)}")
        if not result.ok:
            text = _err_text(result)
            if "No such file" in text:
                raise RemoteNotFoundError(path)
            raise RemoteFilesError(f"chown {path}: {text}")

    async def upload(
        self,
        local: Path,
        remote: str,
        options: TransferOptions,
        progress: ProgressCallback | None = None,
    ) -> None:
        del progress
        local = Path(local)
        if self._scp is None:
            raise UnsupportedByBackendError("No SCP transfer provider was configured")
        temp: str | None = None
        if options.atomic and local.is_file():
            temp = f"{remote}{options.temp_suffix}-{secrets.token_hex(4)}"
        target = temp or remote
        try:
            section = getattr(self._runner, "transfer_section", None)
            if section is None:
                await self._scp.upload(local, target, preserve=options.preserve_mtime)
            else:
                async with section():
                    await self._scp.upload(local, target, preserve=options.preserve_mtime)
            if temp is not None:
                result = await self._run(
                    f"rm -f {escape_sh(remote)}; mv {escape_sh(temp)} {escape_sh(remote)}"
                )
                if not result.ok:
                    text = _err_text(result)
                    if "No such file" in text:
                        raise RemoteNotFoundError(remote)
                    raise RemoteFilesError(f"mv {temp}: {text}")
        except asyncio.CancelledError:
            # Отмена — не ошибка передачи: temp на кассе убрать,
            # исключение уходит дальше как есть
            if temp is not None:
                with suppress(Exception):
                    await self._run(f"rm -f {escape_sh(temp)}")
            raise
        except (OSError, asyncssh.Error) as exc:
            if temp is not None:
                with suppress(Exception):
                    await self._run(f"rm -f {escape_sh(temp)}")
            raise RemoteFilesError(f"scp upload failed: {exc}") from exc
        except RemoteFilesError:
            if temp is not None:
                with suppress(Exception):
                    await self._run(f"rm -f {escape_sh(temp)}")
            raise

    async def download(
        self,
        remote: str,
        local: Path,
        options: TransferOptions,
        progress: ProgressCallback | None = None,
    ) -> None:
        del progress
        local = Path(local)
        if self._scp is None:
            raise UnsupportedByBackendError("No SCP transfer provider was configured")
        temp: str | None = None
        if options.atomic and not local.is_dir():
            temp = str(local.parent / f"{local.name}{options.temp_suffix}-{secrets.token_hex(4)}")
        target = str(temp or local)
        try:
            section = getattr(self._runner, "transfer_section", None)
            if section is None:
                await self._scp.download(remote, target, preserve=options.preserve_mtime)
            else:
                async with section():
                    await self._scp.download(remote, target, preserve=options.preserve_mtime)
            if temp is not None:
                os.replace(temp, local)
        except BaseException:
            if temp is not None:
                with suppress(OSError):
                    os.remove(temp)
            raise

    async def read_file(self, path: str, max_bytes: int = 10 * 1024 * 1024) -> bytes:
        if self._scp is None:
            raise UnsupportedByBackendError("No SCP transfer provider was configured")
        temp = Path(tempfile.gettempdir()) / f"remfiles-read-{secrets.token_hex(8)}"
        try:
            await self.download(path, temp, TransferOptions())
            data = temp.read_bytes()
        except (OSError, asyncssh.Error) as exc:
            raise RemoteFilesError(f"scp read failed: {exc}") from exc
        finally:
            with suppress(OSError):
                temp.unlink()
        if len(data) > max_bytes:
            raise RemoteFilesError(f"{path} exceeds the {max_bytes}-byte read limit")
        return data

    async def write_file_atomic(self, path: str, data: bytes, mode: int | None = None) -> None:
        if self._scp is None:
            raise UnsupportedByBackendError("No SCP transfer provider was configured")
        temp = Path(tempfile.gettempdir()) / f"remfiles-write-{secrets.token_hex(8)}"
        temp_path: str | None = None
        try:
            temp.write_bytes(data)
            temp_path = f"{path}{TransferOptions().temp_suffix}-{secrets.token_hex(4)}"
            await self.upload(temp, temp_path, TransferOptions(atomic=False))
            steps = f"chmod {oct(mode & 0o7777)} {escape_sh(temp_path)}; " if mode is not None else ""
            result = await self._run(f"{steps}mv -f {escape_sh(temp_path)} {escape_sh(path)}")
            if not result.ok:
                text = _err_text(result)
                if "No such file" in text:
                    raise RemoteNotFoundError(path)
                raise RemoteFilesError(f"mv {temp_path}: {text}")
        except BaseException:
            # Отмена или ошибка после заливки temp_path на кассу: файл
            # не оставить жить вечно. rm -f идемпотентен; до заливки
            # temp_path равен None.
            if temp_path is not None:
                with suppress(Exception):
                    await self._run(f"rm -f {escape_sh(temp_path)}")
            raise
        finally:
            with suppress(OSError):
                temp.unlink()
