"""
SSH client — asynchronous SSH connections with automatic password iteration.

Features:
- Async SSH via asyncssh
- Automatic password iteration from config
- Command execution with timeout
- File transfer (SCP)
- Connection pooling and reuse
- Graceful disconnect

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
import os
import threading
from dataclasses import dataclass
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Callable

import asyncssh

from cashcontrol.core import hostkey_confirm
from cashcontrol.core.security.password_manager import PasswordManager
from cashcontrol.infrastructure.audit_logger import audit_log, get_logger
from cashcontrol.infrastructure.config_manager import ConfigManager
from cashcontrol.infrastructure.path_resolver import get_data_dir

if TYPE_CHECKING:
    from pathlib import Path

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


class SSHSession:
    """
    Asynchronous SSH session to a cash register.

    Manages connection lifecycle, automatic password iteration,
    command execution, and file transfers.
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

        self._conn: asyncssh.SSHClientConnection | None = None
        self._password_manager = PasswordManager()
        self._successful_password: str | None = None
        # Лимит одновременных SSH-каналов — предотвращает ChannelOpenError
        self._channel_semaphore = asyncio.Semaphore(4)
        # Сериализация connect: без неё два параллельных вызова проходили
        # проверку _conn до dial'а и создавали два транспорта — второй
        # перезаписывал ссылку, первый оставался открытым без владельца
        self._connect_lock = asyncio.Lock()
        # True с момента закрытия вкладки/abort: ошибки дропа соединения
        # в полёте — штатное следствие, не сбой (логируются без стека)
        self._closing = False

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

    def _record_host_key(self, key: asyncssh.SSHKey | None = None) -> bool:
        """Сохранить ключ сервера (Trust On First Use).

        Ключ берётся из аргумента либо из текущего соединения. Для хоста
        хранится ровно одна строка: при записи нового ключа прежние
        записи того же host_expr уходят. Допись второй строки оставляла бы
        старый ключ доверенным после ротации — asyncssh принимает любое
        совпадение из известных, и подмена по старому ключу осталась бы
        незамеченной.

        Возвращает True только если запись подтверждённо оказалась в файле.
        Если межпроцессная блокировка не взята — файл не изменяется вовсе:
        ни read-modify-write (затёр бы запись другого процесса), ни append
        (мог бы попасть в уже заменённый другим процессом снапшот и быть
        потерян при его replace).
        """
        if key is None:
            assert self._conn is not None
            key = self._conn.get_server_host_key()
        if key is None:
            raise SSHConnectionError(
                f"Server did not present a host key ({self.host})"
            )
        kh_path, host_expr = self._known_hosts_entry()
        kh_path.parent.mkdir(parents=True, exist_ok=True)
        public = key.export_public_key().decode("ascii")
        entry = f"{host_expr} {public}"

        recorded = False
        # threading.Lock сериализует задачи процесса (волна подключения
        # вкладок); файловая блокировка — процессы (portable-копии).
        with _KH_THREAD_LOCK, contextlib.ExitStack() as stack:
            locked = stack.enter_context(_known_hosts_file_lock(kh_path))
            if locked:
                recorded = self._rewrite_known_hosts(kh_path, host_expr, entry)
            else:
                logger.warning(
                    "known_hosts: межпроцессная блокировка не взята за "
                    f"{_KH_LOCK_TIMEOUT}s — ключ {host_expr} не записан"
                )

        if recorded:
            if os.name == "posix":
                with contextlib.suppress(OSError):
                    kh_path.chmod(0o600)
            logger.info(f"Host key recorded for {self.host} (TOFU)")
        return recorded

    def _rewrite_known_hosts(
        self, kh_path, host_expr: str, entry: str
    ) -> bool:
        """read-modify-write под удерживаемой блокировкой.

        Чтение могло не удаться (файл заблокирован и т.п.): тогда
        дописываем в конец, не рискуя потерять ключ, — потеря
        доверенной записи хуже лишней строки. Возвращает True, если
        запись гарантированно в файле.
        """
        try:
            old_lines: list[str] | None = (
                kh_path.read_text(encoding="utf-8").splitlines()
                if kh_path.exists() else []
            )
        except OSError as e:
            logger.warning(f"Не удалось прочитать {kh_path}: {e}")
            old_lines = None

        if old_lines is not None:
            kept = [
                ln for ln in old_lines
                if ln.strip() and ln.split(maxsplit=1)[0] != host_expr
            ]
            kept.append(entry)
            tmp = kh_path.with_suffix(".tmp")
            try:
                tmp.write_text("\n".join(kept) + "\n", encoding="utf-8")
                # Атомарная замена: читатели known_hosts никогда не
                # видят половину файла
                tmp.replace(kh_path)
                return True
            except OSError as e:
                logger.warning(f"Не удалось перезаписать {kh_path}: {e}")
                with contextlib.suppress(OSError):
                    tmp.unlink(missing_ok=True)

        # Read не удался или replace упал: допись — единственный способ
        # не потерять ключ. Мы по-прежнему держим блокировку, так что
        # гонки с другим процессом нет.
        try:
            with kh_path.open("a", encoding="utf-8") as f:
                f.write(entry + "\n")
            return True
        except OSError as e:
            logger.error(f"Запись ключа в {kh_path} не удалась: {e}")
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

    async def _probe_host_key(self) -> asyncssh.SSHKey:
        """Достать ключ сервера БЕЗ отправки пароля.

        Прежний порядок (dial с ``known_hosts=None`` и паролем, вопрос
        после аутентификации) отправлял пароль серверу, чья личность ещё
        не подтверждена: человек-посередине получал секрет до диалога.
        Теперь рукопожатие проходит под ``known_hosts``-матчером без
        доверенных ключей: asyncssh вызывает
        ``validate_host_public_key`` клиента до аутентификации, зонд
        запоминает ключ. Аутентификация не выполняется вовсе — нет ни
        пароля, ни ключей, ни агента, поэтому закономерный итог зонда —
        ``PermissionDenied`` без единого секрета в канале.
        """
        class _CaptureClient(asyncssh.SSHClient):
            def validate_host_public_key(self, host, addr, port, key):
                capture["key"] = key
                return True

        capture: dict = {"key": None}
        # known_hosts как функция-матчер: пустой результат означает «нет
        # доверенных ключей», но включает вызов validate_host_public_key.
        # Пустая строка/байты не годятся: asyncssh подставил бы глобальный
        # ~/.ssh/known_hosts пользователя.
        kwargs: dict = {
            "host": self.host,
            "port": self.port,
            "username": self.login,
            "server_host_key_algs": SERVER_HOST_KEY_ALGS,
            "known_hosts": lambda host, addr, port: ([], [], []),
            "client_keys": [],
            "agent_path": "",
            "client_factory": _CaptureClient,
        }
        with contextlib.suppress(asyncssh.PermissionDenied):
            # ожидаемый итог: аутентифицироваться зонду нечем
            await asyncio.wait_for(asyncssh.connect(**kwargs), timeout=self.timeout)
        key = capture["key"]
        if key is None:
            raise SSHConnectionError(
                f"Сервер {self.host} не предъявил ключ хоста"
            )
        return key

    async def _confirm_first_key(self, key: asyncssh.SSHKey) -> bool:
        """Спросить доверие к ключу при первом контакте.

        Вызывается до записи ключа в known_hosts. Доверие без вопроса —
        только в двух случаях: настройку отключили пользователь, либо
        обработчик не зарегистрирован (headless/тесты) — тогда ключ
        доверяется автоматически, но факт уходит в аудит (см.
        ``hostkey_confirm``), чтобы автодоверие не было молчаливым.
        """
        info = hostkey_confirm.build_info(key, self.host, self.port)
        if not self._config.settings.connection.ssh_confirm_first_key:
            logger.debug(
                f"TOFU: подтверждение отключено настройкой, ключ {info.fingerprint} "
                f"записывается автоматически ({self.host})"
            )
            return True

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
            return True

        trusted = await handler(info)
        audit_log(
            action_type="connection",
            action_name="host_key_confirm",
            target=self.host,
            result="trusted" if trusted else "rejected",
            detail=f"{info.algorithm} {info.fingerprint}",
        )
        return trusted

    async def connect(self) -> None:
        """
        Establish SSH connection with automatic password iteration.

        Tries passwords from config in order. Caches successful password.

        Raises:
            SSHConnectionError: If connection fails with all passwords
        """
        async with self._connect_lock:
            return await self._connect_locked()

    async def _connect_locked(self) -> None:
        """Тело connect под блокировкой _connect_lock."""
        if self._conn and not self._conn.is_closed():
            logger.debug(f"Already connected to {self.host}")
            return

        self._closing = False
        logger.info(f"Connecting to {self.host}:{self.port} as {self.login}")

        # Trust On First Use: при первом контакте ключ сервера узнаётся
        # зондом без пароля, подтверждается пользователем, записывается
        # в data/known_hosts — и только потом соединение с проверкой
        # получает пароль.
        first_contact = not self._is_host_known()
        verify_host_key = not first_contact
        if first_contact:
            probe_key = await self._probe_host_key()
            if not await self._confirm_first_key(probe_key):
                info = hostkey_confirm.build_info(probe_key, self.host, self.port)
                raise HostKeyRejectedError(
                    f"Подключение к {self.host} отменено: пользователь "
                    f"не подтвердил ключ хоста "
                    f"({info.algorithm} {info.fingerprint}). "
                    "Ключ в data/known_hosts не записан."
                )
            if not self._record_host_key(probe_key):
                # Ключ не подтверждён записью: продолжать
                # «как доверенный» нельзя — соединение рвётся
                raise SSHConnectionError(
                    f"Ключ хоста {self.host} не сохранён в "
                    "known_hosts (файл занят другим процессом). "
                    "Подключение прервано, повторите попытку."
                )
            logger.info(
                f"First contact with {self.host}: host key confirmed and "
                "recorded, connecting with verification"
            )
            verify_host_key = True

        # Try passwords in order
        last_error = None
        attempt = 0

        for password in self._password_manager.get_passwords_for_ip(self.host, "ssh"):
            attempt += 1
            try:
                logger.debug(f"SSH attempt {attempt} for {self.host}")

                conn = await self._dial(password, verify_host_key)
                self._conn = conn

                # Success!
                self._successful_password = password
                self._password_manager.cache_success(self.host, password, "ssh")

                logger.info(f"SSH connected to {self.host} (attempt {attempt})")
                audit_log(
                    action_type="connection",
                    action_name="ssh_connect",
                    target=self.host,
                    result="success",
                    attempts=attempt,
                )
                return

            except (
                asyncssh.PermissionDenied,
                asyncssh.PasswordChangeRequired,
            ) as e:
                # Wrong password, try next
                logger.debug(f"SSH auth failed for {self.host}: {e}")
                last_error = e
                continue

            except asyncssh.HostKeyNotVerifiable as e:
                host_expr = self._known_hosts_entry()[1]
                msg = (
                    f"Host key verification failed for {host_expr}: ключ сервера "
                    "не совпадает с сохранённым в data/known_hosts. Возможна "
                    "подмена (MITM) либо устройство перешито. Проверьте ключ и "
                    "при подтверждении удалите строку хоста из known_hosts."
                )
                logger.error(msg)
                audit_log(
                    action_type="connection",
                    action_name="ssh_connect",
                    target=self.host,
                    result="failure",
                    error_message="host key mismatch (possible MITM)",
                )
                raise SSHConnectionError(msg) from e

            except HostKeyRejectedError:
                # Отказ пользователя — решение, а не сетевая ошибка: перебор
                # паролей прекращается, сообщение уходит вызывающему как есть.
                raise

            except TimeoutError as e:
                # Network timeout
                logger.warning(f"SSH timeout connecting to {self.host}")
                last_error = e
                break  # Don't try other passwords if we can't reach host

            except Exception as e:
                # Other errors (network, protocol, etc)
                logger.exception("SSH error connecting [host=%s]", self.host)
                last_error = e
                break

        # All passwords failed
        error_msg = f"SSH connection failed to {self.host}:{self.port}"
        if last_error:
            error_msg += f" - {last_error}"

        logger.error(error_msg)
        audit_log(
            action_type="connection",
            action_name="ssh_connect",
            target=self.host,
            result="failure",
            error_message=str(last_error),
            attempts=attempt,
        )

        raise SSHConnectionError(error_msg)

    async def disconnect(self) -> None:
        """Close SSH connection gracefully."""
        self._closing = True
        if self._conn and not self._conn.is_closed():
            logger.debug(f"Disconnecting from {self.host}")
            self._conn.close()
            await self._conn.wait_closed()
            self._conn = None
            logger.info(f"SSH disconnected from {self.host}")

    def abort(self) -> None:
        """Hard-abort the transport without graceful teardown (sync, safe from GUI)."""
        self._closing = True
        conn = self._conn
        if conn is not None:
            with contextlib.suppress(Exception):
                conn.abort()
            self._conn = None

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
        Execute command on remote host.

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

        Example:
            result = await session.execute("uptime")
            if result.success:
                print(result.stdout)
        """
        if not self._conn or self._conn.is_closed():
            raise SSHConnectionError(f"Not connected to {self.host}")

        timeout = timeout or self.timeout
        assert timeout is not None

        try:
            logger.debug(f"Executing on {self.host}: {command}")

            async with self._channel_semaphore:
                conn = self._conn
                if conn is None or conn.is_closed():
                    # disconnect мог обнулить ссылку, пока ждали семафор
                    raise SSHConnectionError(f"Not connected to {self.host}")

                # conn.run() при отмене/таймауте канал НЕ закрывает
                # (это create_process + wait, а wait() на таймауте только
                # бросает исключение): канал оставался бы открытым с живым
                # удалённым процессом. Держим процесс явно и гасим его.
                process = await conn.create_process(command, encoding=None)
                try:
                    result = await asyncio.wait_for(
                        process.wait(check=False), timeout=timeout
                    )
                except BaseException:
                    # Таймаут или внешняя отмена: удалённый процесс
                    # получает terminate, канал закрывается
                    with contextlib.suppress(Exception):
                        process.terminate()
                    raise

            stdout = _decode(result.stdout).strip()
            stderr = _decode(result.stderr).strip()
            exit_code = result.exit_status or 0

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

        except TimeoutError:
            logger.error(f"Command timeout on {self.host}: {command}")
            raise

        except Exception as exc:
            if self._closing and _is_connection_drop(exc):
                logger.info(
                    "Command cancelled: closing [host=%s] %s", self.host, command
                )
            else:
                logger.exception("Command execution error [host=%s]", self.host)
            raise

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
        if not self._conn or self._conn.is_closed():
            raise SSHConnectionError(f"Not connected to {self.host}")

        conn = self._conn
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
        Download file from remote host via SCP.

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
        if not self._conn or self._conn.is_closed():
            raise SSHConnectionError(f"Not connected to {self.host}")

        conn = self._conn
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

        Needed for long operations with a verbose output, such as ``tar -v``:
        the caller can count lines to show real progress instead of waiting
        for the whole transfer to finish.

        Args:
            command: Shell command to execute
            timeout: Deadline for the whole command in seconds — чтение
                stdout, stderr и завершение процесса укладываются в общий
                лимит; зависший stdout не уводит выполнение за таймаут
            on_line: Called for each stdout line as it arrives

        Returns:
            CommandResult with the full stdout, stderr and exit code
        """
        if not self._conn or self._conn.is_closed():
            raise SSHConnectionError(f"Not connected to {self.host}")

        effective_timeout = timeout if timeout else self.timeout
        loop = asyncio.get_running_loop()
        deadline = loop.time() + float(effective_timeout or 0)
        collected: list[str] = []

        try:
            logger.debug(f"Executing on {self.host}: {command}")

            async with self._channel_semaphore:
                conn = self._conn
                if conn is None or conn.is_closed():
                    # disconnect мог обнулить ссылку, пока ждали семафор
                    raise SSHConnectionError(f"Not connected to {self.host}")
                process = await conn.create_process(command, encoding=None)

                async def _read_stdout() -> None:
                    while True:
                        line = await process.stdout.readline()
                        if not line:
                            return
                        text = _decode(line)
                        collected.append(text)
                        if on_line is not None:
                            on_line(text)

                stdout_task = asyncio.create_task(_read_stdout())
                stderr_task = asyncio.create_task(process.stderr.read())
                try:
                    # Общий deadline на все фазы: чтение потоков идёт
                    # параллельно, так что забитый stderr не блокирует
                    # stdout и наоборот.
                    await asyncio.wait_for(
                        asyncio.gather(stdout_task, stderr_task),
                        timeout=effective_timeout,
                    )
                    remaining = max(deadline - loop.time(), 0.1)
                    await asyncio.wait_for(process.wait(), timeout=remaining)
                except BaseException:
                    # Таймаут или внешняя отмена: гасим удалённый процесс и
                    # reader-задачи, чтобы канал не остался занят висящей
                    # командой.
                    process.terminate()
                    for task in (stdout_task, stderr_task):
                        task.cancel()
                    await asyncio.gather(
                        stdout_task, stderr_task, return_exceptions=True
                    )
                    raise

            exit_code = process.exit_status if process.exit_status is not None else -1
            return CommandResult(
                stdout="".join(collected),
                stderr=_decode(stderr_task.result()),
                exit_code=exit_code,
                success=exit_code == 0,
            )
        except Exception:
            logger.exception(f"Streaming execute failed [host={self.host}]")
            raise

    @property
    def is_connected(self) -> bool:
        """Check if session is connected."""
        return self._conn is not None and not self._conn.is_closed()

    def __repr__(self) -> str:
        status = "connected" if self.is_connected else "disconnected"
        return f"<SSHSession {self.login}@{self.host}:{self.port} [{status}]>"
