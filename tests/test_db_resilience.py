"""Волна 4: отказоустойчивость подсистемы PostgreSQL.

Проверяется поведение, а не наличие вызовов: висящее закрытие, двойной
connect, отмена во время запроса, повторное использование соединения
после таймаута запроса, утилизация осиротевшей сессии при
переподключении вкладки.
"""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

from cashcontrol.core.db import DBConnectionError, DBSession


def _db(timeout: float = 0.2) -> DBSession:
    """DBSession без ConfigManager: настройки подменены заглушкой."""
    db = DBSession.__new__(DBSession)
    db.host = "10.0.0.5"
    db.port = 5432
    db.login = "postgres"
    db.database = "catalog"
    db.timeout = timeout
    db._conn = None
    db._closed = False
    db._successful_password = None
    db._lock = asyncio.Lock()
    db._connect_lock = asyncio.Lock()
    db._config = SimpleNamespace(settings=SimpleNamespace(connection=SimpleNamespace()))
    db._password_manager = SimpleNamespace(
        get_passwords_for_ip=lambda ip, ptype: iter(["pw1"]),
        cache_success=lambda *a, **kw: None,
    )
    return db


class _FakeConn:
    """Подмена asyncpg.Connection: управляемое поведение close/fetch."""

    def __init__(self, *, close_delay: float = 0.0, hang_close: bool = False,
                 fetch_delay: float = 0.0):
        self.close_delay = close_delay
        self.hang_close = hang_close
        self.fetch_delay = fetch_delay
        self.closed = False
        self.terminated = False
        self.queries = 0

    def is_closed(self):
        return self.closed

    async def close(self, **_kw):
        if self.hang_close:
            await asyncio.sleep(3600)
        if self.close_delay:
            await asyncio.sleep(self.close_delay)
        self.closed = True

    def terminate(self):
        self.terminated = True
        self.closed = True

    async def fetch(self, query, *args):
        self.queries += 1
        if self.fetch_delay:
            await asyncio.sleep(self.fetch_delay)
        return [("v",)]


# ── Подключение ───────────────────────────────────────────────────────

async def test_concurrent_connect_creates_one_connection(monkeypatch):
    """Параллельные connect() не создают второе соединение.

    Раньше self._conn перезаписывался, и первое соединение оставалось
    открытым без владельца: Postgres без idle-таймаута держал бы его до
    выхода из процесса.
    """
    import cashcontrol.core.db as db_mod

    created = []

    async def _fake_connect(**_kw):
        await asyncio.sleep(0.05)
        conn = _FakeConn()
        created.append(conn)
        return conn

    monkeypatch.setattr(db_mod.asyncpg, "connect", _fake_connect)

    db = _db()
    await asyncio.gather(db.connect(), db.connect(), db.connect())

    assert len(created) == 1, (
        f"создано соединений: {len(created)} — параллельный connect не "
        "сериализован, лишнее соединение утекло"
    )
    assert db._conn is created[0]


async def test_connect_failure_raises_and_leaves_no_connection(monkeypatch):
    """Недоступный сервер: DBConnectionError, соединения нет, повтор возможен."""
    import cashcontrol.core.db as db_mod

    attempts = []

    async def _fake_connect(**_kw):
        attempts.append(True)
        raise ConnectionRefusedError("refused")

    monkeypatch.setattr(db_mod.asyncpg, "connect", _fake_connect)

    db = _db()
    with pytest.raises(DBConnectionError):
        await db.connect()
    assert db._conn is None
    assert db.is_connected is False

    # сервер вернулся: тот же объект сессии подключается заново
    async def _ok_connect(**_kw):
        conn = _FakeConn()
        return conn

    monkeypatch.setattr(db_mod.asyncpg, "connect", _ok_connect)
    await db.connect()
    assert db.is_connected is True


async def test_connect_timeout_bounded(monkeypatch):
    """Сервер принимает TCP, но не отвечает на handshake: connect не висит."""
    import cashcontrol.core.db as db_mod

    async def _hang_connect(**_kw):
        await asyncio.sleep(3600)

    monkeypatch.setattr(db_mod.asyncpg, "connect", _hang_connect)

    db = _db(timeout=0.1)
    loop = asyncio.get_running_loop()
    with pytest.raises(DBConnectionError):
        await asyncio.wait_for(db.connect(), timeout=2.0)
    assert loop.time() >= 0


# ── Закрытие ──────────────────────────────────────────────────────────

async def test_disconnect_hung_close_terminates_and_raises():
    """Молча пропавшая сеть: close висит — disconnect рвёт сокет terminate-ом.

    Без потолка времени disconnect ждал бы graceful-ответ вечно, а
   finally в визарде и teardown вкладки останавливался на нём.
    """
    conn = _FakeConn(hang_close=True)
    db = _db()
    db._conn = conn

    with pytest.raises(asyncio.TimeoutError):
        await asyncio.wait_for(db.disconnect(), timeout=2.0)

    assert conn.terminated is True, (
        "висящее закрытие не привело к terminate: сокет остался бы "
        "открытым на кассе"
    )


async def test_disconnect_success_clears_reference():
    conn = _FakeConn(close_delay=0.01)
    db = _db()
    db._conn = conn
    await db.disconnect()
    assert conn.closed is True
    assert db._conn is None


async def test_disconnect_retry_after_failed_close_succeeds():
    """Висевшее закрытие не ломает повторный disconnect: ссылка сохранена
    вызывающим (_close_db), второй вызов видит закрытое соединение."""
    conn = _FakeConn(hang_close=True)
    db = _db()
    db._conn = conn

    with pytest.raises(asyncio.TimeoutError):
        await asyncio.wait_for(db.disconnect(), timeout=2.0)

    assert conn.terminated is True
    # _close_db оставила ссылку; terminate уже закрыл соединение
    await db.disconnect()
    assert db.is_connected is False
    assert conn.terminated is True


async def test_disconnect_closed_connection_is_noop():
    db = _db()
    db._conn = _FakeConn()
    db._conn.closed = True
    await db.disconnect()  # не падает
    assert db._conn is not None  # ссылка не тронута, соединение уже закрыто


# ── Запросы: таймаут и отмена ─────────────────────────────────────────

async def test_query_timeout_raises_and_connection_stays_usable():
    """Таймаут запроса: исключение наружу (без ложного успеха), соединение
    не испорчено — asyncpg отменяет запрос отдельным CancelRequest и
    соединение остаётся рабочим (protocol.pyx:650)."""
    conn = _FakeConn(fetch_delay=5.0)
    db = _db()
    db._conn = conn

    with pytest.raises(asyncio.TimeoutError):
        await db.execute("SELECT pg_sleep(100)", timeout=0.1)

    assert conn.is_closed() is False
    conn.fetch_delay = 0.0
    rows = await db.execute("SELECT 1")
    assert rows == [("v",)]


async def test_query_cancelled_error_propagates_and_connection_usable():
    """Отмена задачи во время запроса: CancelledError пробрасывается,
    соединение остаётся рабочим для следующей операции."""
    conn = _FakeConn(fetch_delay=5.0)
    db = _db()
    db._conn = conn

    task = asyncio.create_task(db.execute("SELECT pg_sleep(100)"))
    await asyncio.sleep(0.05)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task

    conn.fetch_delay = 0.0
    rows = await db.execute("SELECT 1")
    assert rows == [("v",)]


async def test_execute_not_connected_raises_without_query():
    db = _db()
    with pytest.raises(DBConnectionError):
        await db.execute("SELECT 1")


# ── Гонка connect/disconnect (доппроверка волны 4) ────────────────────

async def test_late_connect_after_teardown_does_not_revive_session(monkeypatch):
    """connect() висит внутри asyncpg.connect(), disconnect() завершается,
    ПОТОМ connect получает соединение: оно не должно пережить teardown."""
    import cashcontrol.core.db as db_mod

    release = asyncio.Event()
    fresh: list[_FakeConn] = []

    async def _controlled_connect(**_kw):
        await release.wait()
        conn = _FakeConn()
        fresh.append(conn)
        return conn

    monkeypatch.setattr(db_mod.asyncpg, "connect", _controlled_connect)

    db = _db()
    connect_task = asyncio.create_task(db.connect())
    await asyncio.sleep(0.05)  # connect приостановлен внутри asyncpg.connect

    await db.disconnect()  # teardown при пустом _conn: просто завершается

    release.set()  # соединение возвращается ПОСЛЕ teardown
    with pytest.raises(DBConnectionError):
        await connect_task

    assert db._conn is None, "запоздалый connect оживил погашенную сессию"
    assert fresh and fresh[0].terminated, (
        "свежее соединение не закрыто: оно осталось бы открытым без владельца"
    )
    assert db.is_connected is False


async def test_connect_after_teardown_rejects_without_dial(monkeypatch):
    """disconnect() помечает сессию закрытой: новый connect не создаёт
    соединение — реконнект идёт через новый DBSession (setup_db)."""
    import cashcontrol.core.db as db_mod

    dialed = []

    async def _fake_connect(**_kw):
        dialed.append(True)
        return _FakeConn()

    monkeypatch.setattr(db_mod.asyncpg, "connect", _fake_connect)

    db = _db()
    await db.disconnect()
    with pytest.raises(DBConnectionError):
        await db.connect()
    assert not dialed, "connect после teardown полез в сеть с мёртвой сессией"


def _session_with_db(db: DBSession):
    from cashcontrol.core.session import CashSession

    s = CashSession.__new__(CashSession)
    s._ip = "10.0.0.5"
    s._config = SimpleNamespace()
    s.db_connect_task = None
    s.cash_type = "unknown"
    s.cash_type_source = "unknown"
    s._ssh = SimpleNamespace(abort=lambda: None)
    s._db = db
    s._is_connected = True
    s._db_connected = False
    return s


async def test_abort_sync_cancels_db_task_inside_asyncpg_connect(monkeypatch):
    """DB-03, ветка «задача внутри asyncpg.connect»: abort_sync отменяет
    db_connect_task до её пробуждения — _conn не появляется."""
    import cashcontrol.core.db as db_mod

    async def _hang_connect(**_kw):
        await asyncio.sleep(3600)

    monkeypatch.setattr(db_mod.asyncpg, "connect", _hang_connect)

    db = _db()
    session = _session_with_db(db)
    task = asyncio.create_task(db.connect())
    session.db_connect_task = task
    await asyncio.sleep(0.05)  # задача висит внутри asyncpg.connect

    session.abort_sync()

    await asyncio.sleep(0.05)
    assert task.cancelled()
    assert db._conn is None
    assert db.is_connected is False


async def test_abort_sync_closes_conn_that_completed_mid_race(monkeypatch):
    """DB-03, окно «отмена запрошена, но соединение успело вернуться»:
    _cancel_db_task и terminate выполняются синхронно в одном такте цикла —
    задача не может вклиниться между ними; terminate гасит то, что успело."""
    import cashcontrol.core.db as db_mod

    conn = _FakeConn()
    created = []

    async def _instant_connect(**_kw):
        created.append(conn)
        return conn

    monkeypatch.setattr(db_mod.asyncpg, "connect", _instant_connect)

    db = _db()
    session = _session_with_db(db)
    session.db_connect_task = asyncio.create_task(db.connect())
    await asyncio.sleep(0.05)  # задача завершилась, _conn установлен

    session.abort_sync()

    assert conn.terminated, "установленное соединение не разорвано abort_sync"
    assert db._conn is None


# ── DB-06: фолбэк "sco_v3" заменён явным пропуском ────────────────────

async def test_connect_db_true_unknown_type_skips_db_without_fallback():
    """connect_db=True при типе кассы без БД: раньше молча подключался
    "sco_v3" — чужая база, которой на кассе нет. Теперь явный пропуск
    с ошибкой в error_message, DB-сессия не создаётся."""
    from cashcontrol.core.session import CashSession

    class _SSH:
        async def connect(self):
            return None

    s = CashSession.__new__(CashSession)
    s._ip = "127.0.0.1"
    s._config = SimpleNamespace(
        settings=SimpleNamespace(connection=SimpleNamespace(
            connect_timeout=1.0, db_port=5432, db_login="postgres",
            timeout=1.0)))
    s._ssh = _SSH()
    s._db = None
    s._error_message = None
    s._is_connected = False
    s._db_connected = False
    s.cash_type = "unknown"
    s.cash_type_source = "unknown"
    s.db_connect_task = None

    ok = await s.connect(connect_db=True)

    assert ok is True, "SSH-успех не должен зависеть от отсутствия БД"
    assert s._db is None, "создана DB-сессия с фолбэком sco_v3"
    assert s._error_message and "не определяет базу" in s._error_message


# ── GUI: утилизация осиротевшей сессии при переподключении ────────────

def test_reconnect_disposes_stale_session(qapp):
    """Переподключение рвёт SSH/БД старой сессии: db_connect_task старой
    сессии без этого доходит до PostgreSQL на осиротевшем объекте, и
    соединение живёт до конца процесса."""
    from PySide6.QtWidgets import QWidget

    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    disposed = []

    class _OldSession:
        def abort_sync(self):
            disposed.append(True)

    class _Label:
        def setText(self, *_a):
            ...

    w = CashSessionWidget.__new__(CashSessionWidget)
    QWidget.__init__(w)
    w._connect_task = None
    w._info_task = None
    w._session = _OldSession()
    w._vnc_widget = SimpleNamespace(_ip="10.0.0.1")

    async def _noop():
        return None

    w.connect_coro = _noop

    async def _run():
        task = w.start_connecting()
        assert task is not None
        assert disposed == [True], (
            "старая сессия не утилизирована при переподключении"
        )
        assert w._session is None

    asyncio.run(_run())


def test_reconnect_without_old_session_is_safe(qapp):
    from PySide6.QtWidgets import QWidget

    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    class _Label:
        def setText(self, *_a):
            ...

    w = CashSessionWidget.__new__(CashSessionWidget)
    QWidget.__init__(w)
    w._connect_task = None
    w._info_task = None
    w._session = None
    w._vnc_widget = SimpleNamespace(_ip="10.0.0.1")

    async def _noop():
        return None

    w.connect_coro = _noop

    async def _run():
        w.start_connecting()

    asyncio.run(_run())
