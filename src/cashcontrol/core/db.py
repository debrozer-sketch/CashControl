"""
PostgreSQL client — DB session on the Rust core (tokio-postgres).

Slice 4 of the port: connect (password iteration in the kernel,
SQLSTATE 28P01 -> next attempt), execute and lifecycle go through the
cashcore.DbSession bridge. Query timeout cancels the running query
server-side via CancelRequest; the connection stays usable. Queries
are serialized on the facade (asyncio.Lock) — cancel_token of
tokio-postgres is precise only for a single query in flight.

Usage:
    from cashcontrol.core.db import DBSession

    session = DBSession("192.168.1.100")
    await session.connect()
    try:
        rows = await session.execute("SELECT version()")
        print(rows[0])
    finally:
        await session.disconnect()
"""

from __future__ import annotations

import asyncio
import contextlib
import re

from cashcontrol.core.native import cashcore
from cashcontrol.core.security.password_manager import PasswordManager
from cashcontrol.infrastructure.audit_logger import audit_log, get_logger
from cashcontrol.infrastructure.config_manager import ConfigManager

logger = get_logger()

# Число попыток из текста ошибки ядра ("после N попыток").
_ATTEMPTS_RE = re.compile(r"после (\d+) попыток")


class DBConnectionError(Exception):
    """Database connection failed."""

    pass


def _make_bridge(
    host: str,
    port: int,
    login: str,
    database: str,
    connect_timeout_s: float,
    query_timeout_s: float,
) -> cashcore.DbSession:
    """Фабрика моста — точка подмены в тестах (FakeBridge)."""
    return cashcore.DbSession(
        host,
        port=port,
        login=login,
        database=database,
        connect_timeout_s=connect_timeout_s,
        query_timeout_s=query_timeout_s,
    )


class DBSession:
    """
    PostgreSQL-сессия к кассе: ядро (tokio-postgres) через мост.

    Управляет жизненным циклом соединения, перебором паролей,
    исполнением запросов без параметров.
    """

    def __init__(
        self,
        host: str,
        port: int | None = None,
        database: str | None = None,
        config: ConfigManager | None = None,
    ) -> None:
        """
        Initialize DB session.

        Args:
            host: Target hostname or IP
            port: PostgreSQL port (defaults to config value)
            database: Database name (must be passed explicitly; no
                global default)
            config: Optional injected ConfigManager (DI)
        """
        self.host = host
        self._config = config or ConfigManager()
        self.port = port or self._config.settings.connection.db_port
        self.login = self._config.settings.connection.db_login
        self.database = database
        self.timeout = self._config.settings.connection.timeout

        self._password_manager = PasswordManager()
        self._successful_password: str | None = None
        # asyncpg не поддерживал параллельные запросы; паритет: cancel-
        # токен ядра точен только при одном запросе в полёте —
        # сериализация обязательна (инвариант контракта).
        self._lock: asyncio.Lock = asyncio.Lock()
        # Два одновременных connect() без замка создали бы два моста и
        # два соединения (паритет _3).
        self._connect_lock: asyncio.Lock = asyncio.Lock()
        # Флаг жизненного цикла: teardown (disconnect/terminate)
        # завершился, пока connect() ещё висел в ядре. Без флага
        # запоздалый connect оживил бы погашенную сессию.
        self._closed = False
        # Сетевой таймаут ядра: connect/query. Ядро само отменяет
        # запрос по дедлайну (CancelRequest) — фасадный wait_for не
        # нужен (перевод to_thread не отменяет поток, а запрос в ядре
        # гасится детерминированно).
        self._bridge = _make_bridge(
            self.host,
            self.port,
            self.login,
            self.database,
            connect_timeout_s=float(self.timeout),
            query_timeout_s=float(self.timeout),
        )

    async def connect(self) -> None:
        """
        Establish PostgreSQL connection via the Rust bridge.

        Tries passwords from config in order (28P01 -> next attempt,
        other SQLSTATEs fail immediately). Caches successful password.

        Raises:
            DBConnectionError: If connection fails with all passwords
        """
        async with self._connect_lock:
            if self._closed:
                raise DBConnectionError(
                    f"DB session to {self.host} is closed"
                )
            if self._bridge.is_connected():
                logger.debug(
                    f"Already connected to {self.host}:{self.port}/{self.database}"
                )
                return

            logger.info(
                f"Connecting to PostgreSQL {self.host}:{self.port}/{self.database} as {self.login}"
            )

            passwords = list(
                self._password_manager.get_passwords_for_ip(self.host, "db")
            )
            try:
                password = await asyncio.to_thread(
                    self._bridge.connect, passwords
                )
            except RuntimeError as exc:
                if self._closed:
                    # teardown прошёл, пока connect висел в ядре: соединение
                    # уже погашено disconnect-ом, не считаем аварией.
                    logger.warning(
                        f"DB connect to {self.host} discarded: session closed during connect"
                    )
                else:
                    logger.error(f"DB connect failed [host=%s]: {exc}", self.host)
                    audit_log(
                        action_type="connection",
                        action_name="db_connect",
                        target=f"{self.host}:{self.port}/{self.database}",
                        result="failure",
                        error_message=str(exc),
                        attempts=self._attempts(exc),
                    )
                raise DBConnectionError(
                    f"DB connection failed to {self.host}:{self.port}/{self.database}"
                    f" - {exc}"
                ) from exc

            if self._closed:
                # Ядро могло подключиться уже после teardown: гасим
                # свежее соединение немедленно (паритет _3).
                with contextlib.suppress(Exception):
                    await asyncio.to_thread(self._bridge.disconnect)
                logger.warning(
                    f"DB connection to {self.host} discarded: "
                    "session closed during connect"
                )
                raise DBConnectionError(
                    f"DB session to {self.host} was closed during connect"
                )

            self._successful_password = password
            self._password_manager.cache_success(self.host, password, "db")

            logger.info(f"DB connected to {self.host}")
            audit_log(
                action_type="connection",
                action_name="db_connect",
                target=f"{self.host}:{self.port}/{self.database}",
                result="success",
            )

    @staticmethod
    def _attempts(exc: RuntimeError) -> int | None:
        match = _ATTEMPTS_RE.search(str(exc))
        return int(match.group(1)) if match else None

    async def disconnect(self) -> None:
        """Close database connection (kernel drop, идемпотентно).

        Закрытие в ядре — drop клиента: быстрое, без graceful-фазы и
        зависаний на мёртвой сети (паритет terminate из _3). Сессия
        помечается закрытой: reconnect после teardown запрещён.
        """
        self._closed = True
        if self._bridge.is_connected():
            logger.debug(f"Disconnecting from DB {self.host}")
            await asyncio.to_thread(self._bridge.disconnect)
            logger.info(f"DB disconnected from {self.host}")

    def terminate(self) -> None:
        """Контролируемое принудительное закрытие без await.

        Для shutdown из синхронного closeEvent: рвёт соединение
        немедленно. Сессия помечается закрытой: соединение, которое в
        этот момент устанавливает ещё не завершённый connect(), будет
        сброшено (connect увидит _closed после возврата).
        """
        self._closed = True
        if self._bridge.is_connected():
            logger.debug(f"Terminating DB connection {self.host}")
            with contextlib.suppress(Exception):
                self._bridge.terminate()

    # ── Query methods ─────────────────────────────────────────────────

    async def execute(self, query: str, *args: object) -> list[list]:
        """Execute SQL query and return all rows.

        Rows — списки значений по индексу (потребители читают
        row[0]/row[1]; имена колонок не нужны). Таймаут запроса живёт
        в ядре: cancel гасит запрос на сервере, соединение выживает.

        Args:
            query: SQL query string (без параметров — паритет callers).
            *args: Не поддерживаются ядром — явная ошибка, не
                молчаливое игнорирование.

        Raises:
            DBConnectionError: If not connected.
            TimeoutError: On query timeout.
        """
        if args:
            raise TypeError(
                "DBSession.execute не принимает параметры запроса: "
                "паритет ядра (без placeholder-ов)"
            )
        if not self._bridge.is_connected():
            msg = f"Not connected to {self.host}"
            raise DBConnectionError(msg)

        async with self._lock:
            logger.debug(f"Executing query on {self.host}: {query[:100]}...")
            try:
                rows = await asyncio.to_thread(self._bridge.execute, query)
            except RuntimeError as exc:
                text = str(exc)
                if text.startswith("query_timeout:"):
                    logger.error(f"Query timeout on {self.host}: {query[:100]}")
                    raise TimeoutError(
                        f"Query timeout on {self.host}"
                    ) from exc
                if text.startswith("closed:") or text.startswith("server:"):
                    logger.exception("Query error [host=%s]", self.host)
                    raise
                logger.exception("Unexpected query error [host=%s]", self.host)
                raise
            logger.debug(f"Query completed on {self.host}: {len(rows)} rows")
            return rows

    @property
    def is_connected(self) -> bool:
        """Check if session is connected (honest kernel socket state)."""
        return not self._closed and self._bridge.is_connected()

    @property
    def successful_password(self) -> str | None:
        """Password that worked for the current connection."""
        return self._successful_password

    def __repr__(self) -> str:
        # Пароли в repr не попадают принципиально (сторож теста).
        status = "connected" if self.is_connected else "disconnected"
        return (
            f"<DBSession {self.login}@{self.host}:{self.port}/{self.database} "
            f"[{status}]>"
        )
