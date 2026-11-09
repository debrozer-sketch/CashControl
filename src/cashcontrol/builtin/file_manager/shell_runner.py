"""Интерактивный shell-канал поверх одного SSH-соединения."""

from __future__ import annotations

import asyncio
import logging
import secrets
import time
from contextlib import asynccontextmanager, suppress

import asyncssh

from cashcontrol.builtin.file_manager.models import RemoteFilesError, ShellResult

logger = logging.getLogger("cashcontrol.builtin.file_manager.shell_runner")


class SSHShellRunner:
    """Runs shell primitives over a *single persistent interactive shell*.

    asyncssh.spawns a fresh exec channel per ``conn.run()``. Some servers
    (TinyCore/dropbear) stop acknowledging channel opens after a few requests,
    which would hang ``conn.run()`` forever. Using one long-lived interactive
    shell channel sidesteps that and makes browsing on such hosts reliable.
    Each command is framed with a random marker line, so output boundaries and
    exit codes are always recoverable.
    """

    def __init__(self, conn: asyncssh.SSHClientConnection, timeout: float | None = None) -> None:
        self._conn = conn
        self.timeout = timeout if timeout is not None else 15.0
        self._lock = asyncio.Lock()
        self._process: asyncssh.SSHClientProcess | None = None
        self._seq = 0

    async def _ensure_process(self, effective: float) -> asyncssh.SSHClientProcess:
        proc = self._process
        alive = (
            proc is not None
            and not self._conn.is_closed()
            and not proc.stdout.at_eof()
        )
        if alive:
            return proc  # type: ignore[return-value]
        if proc is not None:
            with suppress(OSError, asyncssh.Error):
                proc.close()
            self._process = None
        try:
            opened = await asyncio.wait_for(
                self._conn.create_process(encoding=None), timeout=effective
            )
        except TimeoutError as exc:
            await self._force_close()
            raise RemoteFilesError(
                "Не удалось открыть интерактивный shell на сервере (таймаут)"
            ) from exc
        except (OSError, asyncssh.Error) as exc:
            raise RemoteFilesError(f"Не удалось открыть интерактивный shell: {exc}") from exc
        self._process = opened
        return opened

    async def run(self, command: str, timeout: float | None = None) -> ShellResult:
        effective = timeout if timeout is not None else self.timeout
        async with self._lock:
            proc = await self._ensure_process(effective)
            seq = self._seq
            self._seq += 1
            token = f"RF{seq}_{secrets.token_hex(4)}"
            start = time.monotonic()
            logger.info("Выполняем: %s", command)
            try:
                frame = f"{{ {command}; }} 2>&1; printf '\\n{token}:%s\\n' \"$?\""
                proc.stdin.write(frame.encode() + b"\n")
                await asyncio.wait_for(proc.stdin.drain(), timeout=effective)
                out = bytearray()
                deadline = time.monotonic() + effective
                rc = 1
                while True:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise TimeoutError
                    line = await asyncio.wait_for(proc.stdout.readline(), timeout=remaining)
                    if line is None:
                        raise RemoteFilesError("Интерактивный shell завершился на сервере")
                    if line in (b"", b"\n"):
                        continue
                    if line.startswith(f"{token}:".encode()):
                        rc_str = line[len(token) + 1 :].strip()
                        with suppress(ValueError):
                            rc = int(rc_str)
                        break
                    out += line
                logger.info("Команда выполнена: rc=%d (за %.1f с)", rc, time.monotonic() - start)
                return ShellResult(stdout=bytes(out), stderr=b"", exit_code=rc)
            except TimeoutError as exc:
                logger.warning("Таймаут команды «%s»; пересоздаём shell", command)
                await self._abort()
                raise RemoteFilesError(
                    f"Команда на сервере не выполнена: истекло время ожидания ({effective:.0f} с)"
                ) from exc
            except (OSError, asyncssh.Error) as exc:
                logger.warning("Ошибка «%s»: %s; пересоздаём shell", command, exc)
                await self._abort()
                raise RemoteFilesError(f"Команда на сервере не выполнена: {exc}") from exc

    async def _abort(self) -> None:
        """Drop the current shell channel (unblocks reads stuck on a dead shell)."""
        proc = self._process
        self._process = None
        if proc is None or proc.stdout.at_eof():
            return
        with suppress(Exception):
            proc.close()
            await asyncio.wait_for(proc.wait_closed(), timeout=2.0)

    @asynccontextmanager
    async def transfer_section(self):
        """Hold the shell lock for the duration of a transfer so shell commands
        and the SCP channel never run concurrently on the same connection.
        TinyCore/dropbear starts interleaving protocol traffic badly when a
        shell command and an scp transfer overlap, which wedges the connection.
        The interactive channel is left open — reopening it on dropbear after a
        close + scp pair hangs, so we never close it here.
        """
        async with self._lock:
            yield

    async def _force_close(self) -> None:
        """Close the whole SSH connection to unblock a stuck channel open."""
        conn = self._conn
        if not conn.is_closed():
            logger.warning("Принудительно закрываем SSH-соединение (зависло открытие канала)")
            conn.close()
            with suppress(Exception):
                await asyncio.wait_for(conn.wait_closed(), timeout=2.0)
