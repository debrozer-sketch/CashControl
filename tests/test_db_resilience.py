"""Отказоустойчивость подсистемы PostgreSQL (срез 4: ядро tokio-postgres).

Контракты фасада DBSession: двойной connect, запрет reconnect после
teardown, гонка connect/teardown, живучесть после таймаута запроса,
отмена во время запроса, abort_sync на уровне вкладки. Ядро (перебор
паролей 28P01, cancel-запрос, честный is_closed) покрыто Rust-тестами
cc-db; здесь мост подменён FakeDbBridge (tests/_db_fakes.py).
"""

from __future__ import annotations

import asyncio
import threading
from types import SimpleNamespace

import pytest
from tests._db_fakes import FakeDbBridge

from cashcontrol.core.db import DBConnectionError, DBSession


def _db(timeout: float = 0.2) -> tuple[DBSession, FakeDbBridge]:
    """DBSession с фейковым мостом: без ConfigManager и сети."""

    db = DBSession.__new__(DBSession)
    db.host = "10.0.0.5"
    db.port = 5432
    db.login = "postgres"
    db.database = "catalog"
    db.timeout = timeout
    db._closed = False
    db._successful_password = None
    db._lock = asyncio.Lock()
    db._connect_lock = asyncio.Lock()
    db._bridge = FakeDbBridge()
    db._config = SimpleNamespace(settings=SimpleNamespace(connection=SimpleNamespace()))
    db._password_manager = SimpleNamespace(
        get_passwords_for_ip=lambda ip, ptype: iter(["pw1"]),
        cache_success=lambda *a, **kw: None,
    )
    return db, db._bridge


# ── Подключение ───────────────────────────────────────────────────────

async def test_concurrent_connect_creates_one_connection(monkeypatch):
    """Параллельные connect() не создают второе соединение.

    Два одновременных connect() без замка создали бы два моста и два
    соединения: Postgres без idle-таймаута держал бы второе до выхода
    из процесса.
    """
    db, bridge = _db()
    bridge.slow_connect = 0.05

    await asyncio.gather(db.connect(), db.connect(), db.connect())

    assert len(bridge.connect_calls) == 1, (
        f"мост вызван {len(bridge.connect_calls)} раз — параллельный "
        "connect не сериализован _connect_lock"
    )
    assert db.is_connected is True


async def test_connect_failure_raises_and_leaves_no_connection(monkeypatch):
    """Недоступный сервер: DBConnectionError, соединения нет, повтор возможен."""
    db, bridge = _db()
    bridge.connect_error = "auth_failed: Аутентификация не прошла после 2 попыток"

    with pytest.raises(DBConnectionError):
        await db.connect()
    assert db.is_connected is False
    assert bridge.connected is False

    # сервер вернулся: тот же объект сессии подключается заново
    bridge.connect_error = None
    await db.connect()
    assert db.is_connected is True


async def test_connect_timeout_bounded(monkeypatch):
    """Сервер принимает TCP, но не отвечает на handshake: connect не висит.

    Дедлайн живёт в ядре (connect_timeout_s); фасад возвращает
    DBConnectionError сразу после ответа моста.
    """
    db, bridge = _db(timeout=0.1)
    assert db.timeout == 0.1
    bridge.connect_error = "connect_timeout: Таймаут подключения к БД 10.0.0.5:5432/catalog"

    loop = asyncio.get_running_loop()
    start = loop.time()
    with pytest.raises(DBConnectionError):
        await asyncio.wait_for(db.connect(), timeout=2.0)
    assert loop.time() - start < 2.0


# ── Закрытие ──────────────────────────────────────────────────────────

async def test_disconnect_marks_closed_and_disconnects_bridge():
    """disconnect закрывает мост и запрещает reconnect (контракт _3)."""
    db, bridge = _db()
    await db.connect()
    await db.disconnect()
    assert bridge.disconnected_count == 1
    assert db.is_connected is False


async def test_disconnect_idempotent():
    db, bridge = _db()
    await db.connect()
    await db.disconnect()
    await db.disconnect()  # не падает
    assert bridge.disconnected_count == 1


async def test_terminate_is_sync_and_marks_closed():
    """terminate из closeEvent: без await, сессия закрыта."""
    db, bridge = _db()
    await db.connect()
    db.terminate()  # синхронный вызов, без цикла событий
    assert bridge.terminated is True
    assert db.is_connected is False


# ── Запросы: таймаут и отмена ─────────────────────────────────────────

async def test_query_timeout_raises_and_connection_stays_usable():
    """Таймаут запроса: TimeoutError наружу (без ложного успеха),
    соединение не испорчено — ядро гасит запрос CancelRequest-ом
    (покрыто живым Rust-тестом query_timeout_cancels...)."""
    db, bridge = _db()
    await db.connect()
    bridge.execute_errors.append("query_timeout: Таймаут запроса к БД")

    with pytest.raises(TimeoutError):
        await db.execute("SELECT pg_sleep(100)")

    assert db.is_connected is True
    rows = await db.execute("SELECT 1")
    assert rows == [[1]]


async def test_query_cancelled_error_propagates_and_connection_usable():
    """Отмена задачи во время запроса: CancelledError пробрасывается,
    соединение остаётся рабочим для следующей операции."""
    db, bridge = _db()
    await db.connect()

    release = threading.Event()

    def _blocking_execute(sql: str) -> list[list]:
        release.wait(timeout=5)
        return [[1]]

    bridge.execute = _blocking_execute

    task = asyncio.create_task(db.execute("SELECT pg_sleep(100)"))
    await asyncio.sleep(0.05)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task

    release.set()  # прибрать фоновый поток фейка

    db._bridge = FakeDbBridge()
    db._bridge.connected = True
    rows = await db.execute("SELECT 1")
    assert rows == [[1]]


async def test_execute_with_args_raises_typeerror():
    """args≠0 — явная ошибка, не молчаливое игнорирование."""
    db, bridge = _db()
    await db.connect()
    with pytest.raises(TypeError):
        await db.execute("SELECT $1", 42)
    assert bridge.execute_calls == []


async def test_execute_not_connected_raises_without_query():
    db, bridge = _db()
    with pytest.raises(DBConnectionError):
        await db.execute("SELECT 1")
    assert bridge.execute_calls == []


# ── Гонка connect/disconnect ─────────────────────────────────────────

async def test_late_connect_after_teardown_does_not_revive_session(monkeypatch):
    """connect() висит в ядре, disconnect() завершается, ПОТОМ connect
    получает соединение: оно не должно пережить teardown."""
    db, bridge = _db()

    release = threading.Event()

    def _controlled_connect(passwords):
        release.wait(timeout=5)
        bridge.connected = True
        return passwords[0] if passwords else ""

    bridge.connect = _controlled_connect

    connect_task = asyncio.create_task(db.connect())
    await asyncio.sleep(0.05)  # connect приостановлен в мосту

    await db.disconnect()  # teardown при пустом мосте: просто завершается

    release.set()  # соединение возвращается ПОСЛЕ teardown
    with pytest.raises(DBConnectionError):
        await connect_task

    assert db.is_connected is False, "запоздалый connect оживил погашенную сессию"
    assert bridge.disconnected_count >= 1, (
        "свежее соединение не закрыто: оно осталось бы открытым без владельца"
    )


async def test_connect_after_teardown_rejects_without_dial(monkeypatch):
    """disconnect() помечает сессию закрытой: новый connect не создаёт
    соединение — реконнект идёт через новый DBSession (setup_db)."""
    db, bridge = _db()
    await db.disconnect()
    with pytest.raises(DBConnectionError):
        await db.connect()
    assert not bridge.connect_calls, (
        "connect после teardown полез в сеть с мёртвой сессией"
    )


# ── DB-03: abort_sync на уровне вкладки ───────────────────────────────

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


async def test_abort_sync_cancels_db_task_inside_bridge_connect(monkeypatch):
    """DB-03, ветка «задача внутри моста»: abort_sync отменяет
    db_connect_task до её пробуждения — соединение не появляется."""
    db, bridge = _db()

    release = threading.Event()

    def _hang_connect(passwords):
        release.wait(timeout=5)
        bridge.connected = True
        return passwords[0] if passwords else ""

    bridge.connect = _hang_connect

    session = _session_with_db(db)
    task = asyncio.create_task(db.connect())
    session.db_connect_task = task
    await asyncio.sleep(0.05)  # задача висит в мосту

    session.abort_sync()

    await asyncio.sleep(0.05)
    assert task.cancelled()
    release.set()  # прибрать фоновый поток фейка
    assert db.is_connected is False


async def test_abort_sync_closes_conn_that_completed_mid_race(monkeypatch):
    """DB-03, окно «отмена запрошена, но соединение успело вернуться»:
    _cancel_db_task и terminate выполняются синхронно в одном такте
    цикла — terminate гасит то, что успело."""
    db, bridge = _db()
    session = _session_with_db(db)
    session.db_connect_task = asyncio.create_task(db.connect())
    await asyncio.sleep(0.05)  # задача завершилась, мост подключён

    session.abort_sync()

    assert bridge.terminated, "установленное соединение не разорвано abort_sync"
    assert db.is_connected is False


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
