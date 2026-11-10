"""
SSH client: transport on the Rust core (russh) + asyncssh for transfers.

Slice 3a of the port: connect/auth (password brute-force), TOFU
(hostkey dialog via gate), execute and execute_streaming go through the
cashcore.SshSession bridge (poll event model). The file transfer
(SCP from collect.py) so far raises its own asyncssh connection via
_dial - the kernel and asyncssh share data/known_hosts (the key is
written by the kernel at the TOFU stage, asyncssh verifies it).

Usage:
    from cashcontrol.core.ssh import SSHSession

    session = SSHSession("192.168.1.100")
    await session.connect()
    try:
        result = await session.execute("uptime")
        print(result.stdout)
    finally:
        await session.disconnect()
"""

from __future__ import annotations

import asyncio
import contextlib
import threading
from dataclasses import dataclass
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Callable

from pathlib import Path

import asyncssh

from cashcontrol.core import hostkey_confirm
from cashcontrol.core.native import cashcore
from cashcontrol.core.security.password_manager import PasswordManager
from cashcontrol.infrastructure.audit_logger import audit_log, get_logger
from cashcontrol.infrastructure.config_manager import ConfigManager
from cashcontrol.infrastructure.path_resolver import get_data_dir

logger = get_logger()

# known_hosts — общий файл всех SSH-сессий процесса. Волна
# автоподключения вкладок открывает сессии параллельно: read-modify-write
# без блокировки терял записи чужих касс.
_KH_THREAD_LOCK = threading.Lock()

# Deadline ожидания межпроцессной блокировки known_hosts. Модульный
# атрибут — тесты подменяют на малое значение.
_KH_LOCK_TIMEOUT = 2.0


def _known_hosts_file_lock(kh_path):
    """Межпроцессная блокировка файла known_hosts.

    Обёртка над infrastructure.file_lock: контракт тот же — True, если
    блокировка взята; False — при отказе. Вызывающий при False обязан
    не трогать файл вовсе: ни read-modify-write (затёр бы запись чужого
    процесса), ни append (попал бы в уже заменённый другим процессом
    снапшот и был бы потерян при его replace).
    """
    from cashcontrol.infrastructure.file_lock import file_lock

    return file_lock(kh_path.with_suffix(".lock"), timeout=_KH_LOCK_TIMEOUT)

SERVER_HOST_KEY_ALGS = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "rsa-sha2-512",
    "rsa-sha2-256",
    "ssh-rsa",
]

# Предел одновременных каналов на соединение — задел против
# ChannelOpenError на TinyCore; живёт в ядре (semaphore), здесь —
# константа для сверки с DEFAULT_PARALLEL_WORKERS сборщика.
CHANNEL_LIMIT = 4

# Outer-таймаут ядра на connect при ПЕРВОМ контакте: рукопожатие
# включает ожидание решения пользователя (диалог TOFU) — сеть тут
# ни при чём, ОС сама закроет мёртвый TCP за ~20с. Для известных
# хостов сетевой бюджет остаётся обычным (config.connection.timeout).
_BRIDGE_FIRST_CONNECT_TIMEOUT = 600.0

# Диалог TOFU: сколько ждём пользователя из врат ядра (worker-поток).
_HOSTKEY_DIALOG_TIMEOUT = 300.0

# Текст stderr в StreamEnd ядра при срыве дедлайна команды — маркер
# для перевода в asyncio.TimeoutError (паритет поведения _3).
_KERNEL_STREAM_TIMEOUT_TEXT = "таймаут выполнения команды"

# Защита файловых передач от вечного зависания: при молчаливом обрыве
# сети (keepalive у asyncssh отключён) scp не получает ни данных, ни
# ошибки. Ограничивается не вся передача, а отсутствие прогресса:
# большой архив по медленному каналу получает сколько угодно времени,
# пока блоки реально идут. Значения подобраны по характеру передач
# CashControl (архивы логов, конфиги, скрипты — блок прогресса приходит
# каждые доли секунды на LAN; пауза в минуту означает мёртвый канал).
TRANSFER_STALL_TIMEOUT = 60.0
TRANSFER_POLL_INTERVAL = 1.0


@dataclass
class CommandResult:
    """Result of SSH command execution."""

    stdout: str
    stderr: str
    exit_code: int
    success: bool


def _decode(data: bytes | str | None) -> str:
    """Привести вывод команды к тексту.

    Кассы отдают не только utf-8: при неудаче используется cp1251,
    иначе одна битая строка в выводе обнуляла бы весь результат.
    """
    if not data:
        return ""
    if isinstance(data, str):
        return data
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError:
        return data.decode("cp1251", errors="replace")


class SSHConnectionError(Exception):
    """SSH connection failed."""

    pass


class HostKeyRejectedError(SSHConnectionError):
    """Пользователь отказался доверять ключу хоста при первом контакте.

    Отдельный класс нужен, чтобы отказ не проваливался в общий обработчик
    «прочих ошибок» перебора паролей: отказ — решение пользователя, а не
    сетевая проблема, и повторять попытки с другими паролями после него
    бессмысленно.
    """

    pass


# Ошибки, означающие «транспорт уже рванул»: при штатном закрытии
# вкладки это следствие, а не сбой — логируются одной строкой без стека
_DROP_ERRORS = (
    SSHConnectionError,
    OSError,
    asyncssh.ChannelOpenError,
    asyncssh.ConnectionLost,
    asyncssh.DisconnectError,
)


def _is_connection_drop(exc: Exception) -> bool:
    if isinstance(exc, _DROP_ERRORS):
        return True
    # asyncssh оборачивает транспортные ошибки внутри OSError-подклассов
    # с разным текстом; надёжнее проверять тип, а не текст
    return isinstance(exc.__cause__, _DROP_ERRORS) if exc.__cause__ else False


def _make_bridge(
    host: str,
    kh_path: Path,
    port: int,
    username: str,
    connect_timeout_s: float,
    exec_timeout_s: float,
) -> cashcore.SshSession:
    """Фабрика моста — точка подмены в тестах (FakeBridge)."""
    return cashcore.SshSession(
        host,
        str(kh_path),
        port=port,
        username=username,
        connect_timeout_s=connect_timeout_s,
        exec_timeout_s=exec_timeout_s,
        channel_limit=CHANNEL_LIMIT,
    )


class SSHSession:
    """
    SSH-сессия к кассе: транспорт ядра (russh) + asyncssh для передач.

    Управляет жизненным циклом соединения, перебором паролей, TOFU,
    исполнением команд. Передачи файлов ходят через собственное
    asyncssh-соединение (ленивое), известный пароль уже получен ядром.
    """

    def __init__(
        self, host: str, port: int | None = None,
        config: ConfigManager | None = None,
    ) -> None:
        """
        Initialize SSH session.

        Args:
            host: Target hostname or IP
            port: SSH port (defaults to config value)
            config: Optional injected ConfigManager (DI)
        """
        self.host = host
        self._config = config or ConfigManager()
        self.port = port or self._config.settings.connection.ssh_port
        self.login = self._config.settings.connection.ssh_login
        self.timeout = self._config.settings.connection.timeout

        self._password_manager = PasswordManager()
        self._successful_password: str | None = None
        # True с момента закрытия вкладки/abort: ошибки дропа соединения
        # в полёте — штатное следствие, не сбой (логируются без стека)
        self._closing = False
        # Ленивое asyncssh-соединение для SCP-передач (см.
        # _ensure_transfer_conn); ядро команд его не использует.
        self._conn: asyncssh.SSHClientConnection | None = None
        self._loop: asyncio.AbstractEventLoop | None = None
        # Ядро: handshake включает ожидание диалога TOFU при первом
        # контакте — ему даётся широкий outer-таймаут; известным
        # хостам — сетевой.
        first_contact = not self._is_host_known()
        self._bridge = _make_bridge(
            self.host,
            self.known_hosts_file(),
            self.port,
            self.login,
            (
                _BRIDGE_FIRST_CONNECT_TIMEOUT
                if first_contact
                else float(self.timeout)
            ),
            float(self.timeout),
        )
        # Врата TOFU регистрируются сразу: handshake ядра зовёт их
        # до аутентификации, решение приходит из GUI-потока.
        self._bridge.set_hostkey_handler(self._hostkey_gate)

    @property
    def is_closing(self) -> bool:
        """Соединение закрывается по нашей инициативе (закрытие вкладки)."""
        return self._closing

    @staticmethod
    def known_hosts_file() -> Path:
        return get_data_dir() / "known_hosts"

    @staticmethod
    def host_expression(host: str, port: int) -> str:
        """Формат записи known_hosts: [host]:port для нестандартных портов."""
        return f"[{host}]:{port}" if port != 22 else host

    @classmethod
    def is_host_trusted(cls, host: str, port: int) -> bool:
        """TOFU-проверка без создания соединения (для внешних клиентов)."""
        kh_path = cls.known_hosts_file()
        if not kh_path.exists():
            return False
        host_expr = cls.host_expression(host, port)
        try:
            lines = kh_path.read_text(encoding="utf-8").splitlines()
        except OSError:
            return False
        return any(
            (parts := line.split()) and parts[0] == host_expr for line in lines
        )

    def _known_hosts_entry(self) -> tuple[Path, str]:
        return self.known_hosts_file(), self.host_expression(self.host, self.port)

    def _is_host_known(self) -> bool:
        """TOFU-проверка: есть ли запись для этого хоста в data/known_hosts."""
        kh_path, host_expr = self._known_hosts_entry()
        if not kh_path.exists():
            return False
        try:
            lines = kh_path.read_text(encoding="utf-8").splitlines()
        except OSError:
            return False
        for line in lines:
            parts = line.split()
            if parts and parts[0] == host_expr:
                return True
        return False

    async def _dial(
        self, password: str, verify_host_key: bool
    ) -> asyncssh.SSHClientConnection:
        kwargs: dict = {
            "host": self.host,
            "port": self.port,
            "username": self.login,
            "password": password,
            "server_host_key_algs": SERVER_HOST_KEY_ALGS,
        }
        if verify_host_key:
            kwargs["known_hosts"] = str(self._known_hosts_entry()[0])
        else:
            kwargs["known_hosts"] = None
        return await asyncio.wait_for(asyncssh.connect(**kwargs), timeout=self.timeout)


    def _hostkey_gate(
        self,
        decision: str,
        expected: str | None,
        algorithm: str,
        bits: int,
        fingerprint: str,
    ) -> tuple[bool, bool]:
        """Врата TOFU: вызывает ядро из handshake (worker-поток).

        Синхронно, с GIL (block_on идёт в allow_threads). Решение
        пользователя доставляется через run_coroutine_threadsafe на
        главный цикл: диалог Qt обязан жить в GUI-потоке, а connect —
        в worker-потоке (блокирующий block_on ядра).

        Возвращает (accepted, forget). Ключ, изменившийся против
        known_hosts, без специализированного диалога отклоняется —
        паритет _3 (сообщение подсказывает удалить строку хоста).
        """
        info = hostkey_confirm.HostKeyInfo(
            host=self.host, port=self.port,
            algorithm=algorithm, bits=bits, fingerprint=fingerprint,
        )
        if decision == "changed":
            logger.warning(
                f"TOFU: ключ хоста {self.host} изменился "
                f"({info.algorithm} {info.fingerprint}, был "
                f"{expected}) — подключение отклонено"
            )
            audit_log(
                action_type="connection",
                action_name="host_key_mismatch",
                target=self.host,
                result="rejected",
                detail=f"{info.algorithm} {info.fingerprint}",
            )
            return False, False

        if not self._config.settings.connection.ssh_confirm_first_key:
            logger.debug(
                f"TOFU: подтверждение отключено настройкой, ключ "
                f"{info.fingerprint} записывается автоматически ({self.host})"
            )
            return True, False

        handler = hostkey_confirm.get_handler()
        if handler is None:
            logger.warning(
                f"TOFU: интерфейс подтверждения недоступен (headless/тесты), "
                f"ключ хоста {self.host} доверен автоматически: "
                f"{info.algorithm} {info.fingerprint}"
            )
            audit_log(
                action_type="connection",
                action_name="host_key_auto_trusted",
                target=self.host,
                result="trusted",
                detail="no_ui",
            )
            return True, False

        loop = self._loop
        if loop is None or loop.is_closed():
            audit_log(
                action_type="connection",
                action_name="host_key_auto_trusted",
                target=self.host,
                result="trusted",
                detail="no_loop",
            )
            return True, False

        async def _ask() -> bool:
            return bool(await handler(info))

        future = asyncio.run_coroutine_threadsafe(_ask(), loop)
        try:
            trusted = bool(future.result(timeout=_HOSTKEY_DIALOG_TIMEOUT))
        except Exception:
            logger.exception("TOFU dialog failed [host=%s]", self.host)
            trusted = False
        audit_log(
            action_type="connection",
            action_name="host_key_confirm",
            target=self.host,
            result="trusted" if trusted else "rejected",
            detail=f"{info.algorithm} {info.fingerprint}",
        )
        return trusted, False

    def _bridge_failure(self, exc: RuntimeError) -> Exception:
        """Классификация RuntimeError моста в типы _3 (паритет catch)."""
        text = str(exc)
        if text.startswith("host_key_mismatch:"):
            return HostKeyRejectedError(
                f"Подключение к {self.host} отменено: ключ хоста не принят. "
                "Ключ в data/known_hosts не записан."
            )
        if text.startswith("command_timeout:"):
            return TimeoutError(
                f"Command timeout on {self.host}"
            )
        if text.startswith("connect_timeout:"):
            return TimeoutError(f"SSH timeout connecting to {self.host}")
        return SSHConnectionError(
            f"SSH connection failed to {self.host}:{self.port} - {text}"
        )

    def _log_drop_if_closing(self, command: str) -> None:
        """Штатный дроп при закрытии вкладки — одна строка без стека."""
        if self._closing:
            logger.info(
                "Command cancelled: closing [host=%s] %s", self.host, command
            )

    async def connect(self) -> None:
        """
        Establish SSH connection via the Rust bridge.

        Password iteration happens in the kernel; TOFU decision is
        delivered to the GUI dialog from the gate callback.

        Raises:
            SSHConnectionError: If connection fails with all passwords
            HostKeyRejectedError: If the host key was rejected
        """
        if self._bridge.is_connected():
            logger.debug(f"Already connected to {self.host}")
            return
        self._closing = False
        self._loop = asyncio.get_running_loop()
        logger.info(f"Connecting to {self.host}:{self.port} as {self.login}")

        passwords = list(
            self._password_manager.get_passwords_for_ip(self.host, "ssh")
        )
        try:
            password = await asyncio.to_thread(self._bridge.connect, passwords)
        except RuntimeError as exc:
            failure = self._bridge_failure(exc)
            if self._closing:
                self._log_drop_if_closing("connect")
            else:
                logger.error(f"SSH connect failed [host=%s]: {exc}", self.host)
                audit_log(
                    action_type="connection",
                    action_name="ssh_connect",
                    target=self.host,
                    result="failure",
                    error_message=str(exc),
                )
            raise failure from exc

        self._successful_password = password
        self._password_manager.cache_success(self.host, password, "ssh")
        logger.info(f"SSH connected to {self.host}")
        audit_log(
            action_type="connection",
            action_name="ssh_connect",
            target=self.host,
            result="success",
        )

    async def disconnect(self) -> None:
        """Close SSH connection gracefully (kernel transport + transfer conn)."""
        self._closing = True
        if self._conn is not None:
            with contextlib.suppress(Exception):
                if not self._conn.is_closed():
                    self._conn.close()
                    await self._conn.wait_closed()
            self._conn = None
        bridge = self._bridge
        if bridge is not None and bridge.is_connected():
            logger.debug(f"Disconnecting from {self.host}")
            await asyncio.to_thread(bridge.disconnect)
            logger.info(f"SSH disconnected from {self.host}")

    def abort(self) -> None:
        """Hard-abort the transport without graceful teardown (sync, safe from GUI)."""
        self._closing = True
        conn = self._conn
        if conn is not None:
            with contextlib.suppress(Exception):
                conn.abort()
            self._conn = None
        bridge = self._bridge
        if bridge is not None:
            with contextlib.suppress(Exception):
                bridge.abort()
    @property
    def successful_password(self) -> str | None:
        """Password that worked for the current connection (for KiTTY/WinSCP launchers)."""
        return self._successful_password

    async def execute(
        self,
        command: str,
        timeout: float | None = None,
        check: bool = False,
    ) -> CommandResult:
        """
        Execute command on the remote host via the Rust bridge.

        Args:
            command: Shell command to execute
            timeout: Command timeout in seconds (defaults to session timeout)
            check: If True, raise exception on non-zero exit code

        Returns:
            CommandResult with stdout, stderr, exit_code

        Raises:
            SSHConnectionError: If not connected
            asyncio.TimeoutError: If command times out
            RuntimeError: If check=True and exit code != 0
        """
        bridge = self._bridge
        if bridge is None or not bridge.is_connected():
            raise SSHConnectionError(f"Not connected to {self.host}")

        timeout = timeout or self.timeout
        assert timeout is not None

        try:
            logger.debug(f"Executing on {self.host}: {command}")
            raw = await asyncio.to_thread(bridge.execute, command, timeout)
        except TimeoutError:
            logger.error(f"Command timeout on {self.host}: {command}")
            raise
        except RuntimeError as exc:
            if self._closing and "disconnected" in str(exc):
                self._log_drop_if_closing(command)
            else:
                logger.exception("Command execution error [host=%s]", self.host)
            raise self._bridge_failure(exc) from exc

        stdout = raw["stdout"].strip()
        stderr = raw["stderr"].strip()
        exit_code = raw["exit_code"]

        cmd_result = CommandResult(
            stdout=stdout,
            stderr=stderr,
            exit_code=exit_code,
            success=(exit_code == 0),
        )

        if check and not cmd_result.success:
            raise RuntimeError(
                f"Command failed with exit code {exit_code}: {stderr}"
            )

        logger.debug(
            f"Command completed on {self.host}: exit={exit_code}, "
            f"stdout={len(stdout)} bytes, stderr={len(stderr)} bytes"
        )
        return cmd_result

    async def _guarded_transfer(
        self,
        transfer_factory: Callable[[Callable[..., None]], asyncio.Future],
        timeout: float | None,
        stall_timeout: float | None,
        caller_progress: Callable[[str, str, int, int], None] | None,
    ) -> None:
        """Передача под двумя сторожами: общий таймаут и неактивность.

        Прогресс отслеживается через собственный progress_handler,
        вживлённый в asyncssh.scp: он вызывается на каждый переданный
        блок и сбрасывает счётчик неактивности, после чего зовёт
        обработчик вызывающего кода. Зависшая передача (сеть умерла без
        RST) ловится по stall_timeout, слишком долгая, но живая — не
        ограничивается ничем, кроме явного timeout.
        """
        import time as _time

        last_activity = {"t": _time.monotonic()}

        def _progress(src, dst, copied: int, total: int) -> None:
            last_activity["t"] = _time.monotonic()
            if caller_progress is not None:
                caller_progress(src, dst, copied, total)

        task = asyncio.ensure_future(transfer_factory(_progress))
        loop = asyncio.get_running_loop()
        deadline = loop.time() + timeout if timeout else None
        try:
            while True:
                wait_for = TRANSFER_POLL_INTERVAL
                if deadline is not None:
                    remaining = deadline - loop.time()
                    if remaining <= 0:
                        raise TimeoutError(
                            f"Transfer to {self.host} exceeded {timeout}s"
                        )
                    wait_for = min(wait_for, remaining)
                done, _ = await asyncio.wait({task}, timeout=wait_for)
                if done:
                    await task  # пробросить результат или исключение scp
                    return
                now = loop.time()
                if deadline is not None and now >= deadline:
                    raise TimeoutError(
                        f"Transfer to {self.host} exceeded {timeout}s"
                    )
                if (
                    stall_timeout is not None
                    and now - last_activity["t"] > stall_timeout
                ):
                    raise TimeoutError(
                        f"Transfer to {self.host} stalled: no progress "
                        f"for {stall_timeout}s"
                    )
        except BaseException:
            # Таймаут, неактивность или внешняя отмена: отменяем задачу —
            # asyncssh в scp закрывает канал в finally (scp.py:592)
            if not task.done():
                task.cancel()
                with contextlib.suppress(BaseException):
                    await asyncio.wait({task}, timeout=5.0)
            raise

    async def _ensure_transfer_conn(self) -> asyncssh.SSHClientConnection:
        """Ленивое asyncssh-соединение для SCP-передач.

        Ядро команда/стриминг не отдаёт объект соединения, а передачи
        (collect.py) идут через asyncssh.scp. Отдельный dial с проверкой
        known_hosts: ключ уже записан ядром при TOFU, пароль — тот,
        на котором вошло ядро (паттерн drop_upload из _3).
        """
        if self._conn is not None and not self._conn.is_closed():
            return self._conn
        password = self._successful_password
        if not password:
            raise SSHConnectionError(
                f"Not connected to {self.host}: нет пароля для передачи"
            )
        conn = await self._dial(password, verify_host_key=True)
        self._conn = conn
        return conn

    async def upload_file(
        self, local_path: str, remote_path: str, preserve: bool = True,
        timeout: float | None = None,
        stall_timeout: float | None = TRANSFER_STALL_TIMEOUT,
    ) -> None:
        """
        Upload file to remote host via SCP.

        Args:
            local_path: Local file path
            remote_path: Remote file path
            preserve: Preserve file attributes
            timeout: Whole-transfer deadline in seconds; None — без общего
                лимита. Защиту от вечного зависания даёт stall_timeout.
            stall_timeout: Максимум времени без прогресса (сек). None —
                отключить сторожа неактивности (передача может зависнуть
                навсегда при молчаливом обрыве сети).

        Raises:
            SSHConnectionError: If not connected
        """
        conn = await self._ensure_transfer_conn()
        try:
            logger.info(f"Uploading to {self.host}: {local_path} -> {remote_path}")

            def _factory(progress: Callable[..., None]) -> asyncio.Future:
                return asyncio.ensure_future(
                    asyncssh.scp(
                        local_path,
                        (conn, remote_path),
                        preserve=preserve,
                        progress_handler=progress,
                    )
                )

            await self._guarded_transfer(_factory, timeout, stall_timeout, None)

            logger.info(f"Upload completed to {self.host}: {remote_path}")

        except Exception:
            logger.exception("Upload failed [host=%s]", self.host)
            raise

    async def _try_kernel_sftp(self):
        """SFTP-канал ядра поверх основной сессии (срез 3в) или None.

        Dropbear не отдаёт подсистему (мгновенный sftp_no_subsystem),
        занятый пул каналов тоже даёт быстрый отказ — в обоих случаях
        вызывающий уходит в legacy-тракт (asyncssh dial).
        """
        bridge = getattr(self, "_bridge", None)
        if self._closing or bridge is None or not bridge.is_connected():
            return None
        try:
            return await asyncio.to_thread(self._bridge.open_sftp)
        except RuntimeError as exc:
            logger.debug("kernel SFTP недоступен: %s", exc)
            return None

    async def download_file(
        self,
        remote_path: str,
        local_path: str,
        preserve: bool = True,
        progress_handler: Callable[[str, str, int, int], None] | None = None,
        timeout: float | None = None,
        stall_timeout: float | None = TRANSFER_STALL_TIMEOUT,
    ) -> None:
        """
        Download file from remote host: kernel SFTP, fallback SCP.

        Args:
            remote_path: Remote file path
            local_path: Local file path
            preserve: Preserve file attributes
            progress_handler: Optional callback for progress reporting.
                Called as (srcpath, dstpath, bytes_copied, total_bytes)
                after each transferred block.
            timeout: Whole-transfer deadline in seconds; None — без общего
                лимита.
            stall_timeout: Максимум времени без прогресса (сек). None —
                отключить сторожа неактивности.

        Raises:
            SSHConnectionError: If not connected
        """
        # Срез 3в: SFTP ядра (Ubuntu); dropbear/занятые каналы — legacy dial.
        sftp = await self._try_kernel_sftp()
        if sftp is not None:
            from cashcontrol.core.sftp import guarded_kernel_transfer

            logger.info(
                f"Downloading from {self.host} (kernel SFTP): "
                f"{remote_path} -> {local_path}"
            )
            try:
                await guarded_kernel_transfer(
                    lambda: asyncio.to_thread(
                        sftp.download, remote_path, Path(local_path)
                    ),
                    poll=sftp.poll_progress,
                    cancel=sftp.cancel,
                    src_dst=(remote_path, local_path),
                    progress=progress_handler,
                    stall_timeout=(
                        stall_timeout
                        if stall_timeout is not None
                        else TRANSFER_STALL_TIMEOUT * 100
                    ),
                )
                logger.info(f"Download completed from {self.host}: {local_path}")
                return
            finally:
                with contextlib.suppress(Exception):
                    await asyncio.to_thread(sftp.close)

        conn = await self._ensure_transfer_conn()
        try:
            logger.info(f"Downloading from {self.host}: {remote_path} -> {local_path}")

            def _factory(progress: Callable[..., None]) -> asyncio.Future:
                return asyncio.ensure_future(
                    asyncssh.scp(
                        (conn, remote_path),
                        local_path,
                        preserve=preserve,
                        progress_handler=progress,
                    )
                )

            await self._guarded_transfer(
                _factory, timeout, stall_timeout, progress_handler
            )

            logger.info(f"Download completed from {self.host}: {local_path}")

        except Exception:
            logger.exception(f"Download failed [host={self.host}]")
            raise

    async def execute_streaming(
        self,
        command: str,
        timeout: int | float | None = None,
        on_line: Callable[[str], None] | None = None,
    ) -> CommandResult:
        """
        Run a command and deliver stdout line by line while it runs.

        Стриминг идёт через ядро: строки приходят событиями
        stream_line в poll()-канал, терминал — stream_end с
        exit_code/stderr (паритет _3: collect.py читает результат
        после потока). Общий deadline и terminate по таймауту — в
        ядре; Python только переводит событие таймаута в
        asyncio.TimeoutError.

        Args:
            command: Shell command to execute
            timeout: Deadline for the whole command in seconds
            on_line: Called for each stdout line as it arrives

        Returns:
            CommandResult with the full stdout, stderr and exit code
        """
        bridge = self._bridge
        if bridge is None or not bridge.is_connected():
            raise SSHConnectionError(f"Not connected to {self.host}")

        effective_timeout = timeout if timeout else self.timeout
        collected: list[str] = []

        try:
            logger.debug(f"Executing on {self.host}: {command}")
            stream_id = await asyncio.to_thread(
                bridge.execute_streaming, command, float(effective_timeout)
            )

            stderr = ""
            exit_code = -1
            while True:
                event = bridge.poll()
                if event is not None:
                    kind = event["type"]
                    if kind == "stream_line" and event["id"] == stream_id:
                        text = event["line"]
                        collected.append(text)
                        if on_line is not None:
                            on_line(text)
                    elif kind == "stream_end" and event["id"] == stream_id:
                        stderr = event["stderr"]
                        exit_code = event["exit_code"]
                        break
                    elif kind == "disconnected":
                        raise SSHConnectionError(
                            f"Соединение потеряно во время команды: "
                            f"{event['reason']}"
                        )
                else:
                    await asyncio.sleep(0.01)

            if exit_code == -1 and stderr == _KERNEL_STREAM_TIMEOUT_TEXT:
                raise TimeoutError(
                    f"Command timeout on {self.host}: {command}"
                )

            return CommandResult(
                stdout="".join(collected),
                stderr=stderr,
                exit_code=exit_code,
                success=exit_code == 0,
            )
        except TimeoutError:
            raise
        except RuntimeError as exc:
            if self._closing and "disconnected" in str(exc):
                self._log_drop_if_closing(command)
            else:
                logger.exception(f"Streaming execute failed [host={self.host}]")
            raise self._bridge_failure(exc) from exc
        except SSHConnectionError:
            raise
        except Exception:
            logger.exception(f"Streaming execute failed [host={self.host}]")
            raise

    @property
    def is_connected(self) -> bool:
        """Check if session is connected (kernel transport state)."""
        bridge = self._bridge
        return bridge is not None and bridge.is_connected()
    def __repr__(self) -> str:
        status = "connected" if self.is_connected else "disconnected"
        return f"<SSHSession {self.login}@{self.host}:{self.port} [{status}]>"
