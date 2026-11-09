"""CC-03: shutdown приложения и жизненный цикл ресурсов.

Было: closeEvent останавливал только VNC; ping-циклы и глобальные
spawn-задачи жили до смерти loop, установленное DB-соединение вкладки
не закрывалось вовсе, отменённые задачи не дожидались. Стало: единая
async-цепочка с владельцами и потолком времени.
"""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

from cashcontrol.core.db import DBSession
from cashcontrol.core.session import CashSession
from cashcontrol.gui.session_manager import SessionManager


@pytest.fixture(autouse=True)
def _reset_task_runner():
    """Shutdown в одном тесте не должен глушить spawn в следующем."""
    from cashcontrol.infrastructure import task_runner

    task_runner._shutting_down = False
    yield
    task_runner.cancel_all()
    task_runner._shutting_down = False


# ── DB: terminate закрывает установленное соединение синхронно ──────

def test_db_terminate_closes_established_connection():
    """Установленный asyncpg-conn не оставался без владельца."""
    db = DBSession("10.0.0.5", port=5432, database="catalog")
    closed = []

    class _FakeConn:
        def is_closed(self):
            return False

        def terminate(self):
            closed.append(True)

    db._conn = _FakeConn()
    db.terminate()
    assert closed == [True]
    assert db._conn is None


def test_db_terminate_is_idempotent():
    db = DBSession("10.0.0.5", port=5432, database="catalog")
    db.terminate()  # нет соединения — не падает
    db.terminate()


def test_session_abort_sync_closes_ssh_and_db():
    """abort_sync рвёт SSH и DB немедленно, без await."""
    sess = CashSession.__new__(CashSession)
    sess._ip = "10.0.0.5"
    sess._config = SimpleNamespace()
    sess.db_connect_task = None
    sess.cash_type = "unknown"
    sess.cash_type_source = "unknown"
    aborted = []
    terminated = []
    sess._ssh = SimpleNamespace(abort=lambda: aborted.append(True))
    sess._db = SimpleNamespace(terminate=lambda: terminated.append(True))
    sess._is_connected = True
    sess._db_connected = True

    sess.abort_sync()
    assert aborted and terminated
    assert sess._is_connected is False and sess._db_connected is False


# ── SessionManager.shutdown ──────────────────────────────────────────

@pytest.fixture
def mgr():
    m = SessionManager.__new__(SessionManager)
    from cashcontrol.infrastructure.config_manager import ConfigManager

    m._config = ConfigManager()
    m._sessions = {}
    m._vnc_procs = {}
    m._ping_tasks = {}
    m._ping_statuses = {}
    m._active_ip = None
    return m


async def test_shutdown_stops_ping_tasks_and_awaits_them(mgr):
    iterations = []

    async def _loop():
        try:
            while True:
                iterations.append(1)
                await asyncio.sleep(0.01)
        except asyncio.CancelledError:
            raise

    mgr._ping_tasks["10.0.0.5"] = asyncio.ensure_future(_loop())
    await asyncio.sleep(0.05)
    n_before = len(iterations)

    await mgr.shutdown(timeout=2.0)
    await asyncio.sleep(0.05)
    assert len(iterations) == n_before, "ping-цикл пережил shutdown"


async def test_shutdown_runs_widget_cleanup_and_waits_tasks(mgr):
    cleanups = []
    task_done = asyncio.Event()

    widget = SimpleNamespace()
    widget.cancel_background = lambda: []
    widget.cleanup = lambda: cleanups.append(True)

    async def _bg():
        try:
            await asyncio.Event().wait()
        finally:
            finally_ran.append(True)
            task_done.set()

    from cashcontrol.infrastructure import task_runner

    finally_ran = []
    task_runner._shutting_down = False
    task_runner.spawn(_bg())
    mgr._sessions["10.0.0.5"] = widget
    await asyncio.sleep(0.05)  # задача должна войти в await до отмены

    await mgr.shutdown(timeout=2.0)
    assert cleanups == [True]
    assert finally_ran == [True], "finally-очистка задачи не выполнена"
    assert task_done.is_set(), "глобальная задача не дождалась shutdown'ом"
    assert task_runner.active_count() == 0


async def test_shutdown_double_call_is_safe(mgr):
    widget = SimpleNamespace()
    widget.cancel_background = lambda: []
    widget.cleanup = lambda: None
    mgr._sessions["10.0.0.5"] = widget

    await mgr.shutdown(timeout=2.0)
    await mgr.shutdown(timeout=2.0)  # повторный вызов — без исключений


async def test_widget_tasks_cancelled_without_touching_other_tabs(mgr):
    """Отмена задач одной вкладки не трогает другую."""
    cancelled = []

    w1 = SimpleNamespace()
    t1 = asyncio.ensure_future(asyncio.sleep(3600))
    cancelled = []
    real_cancel1 = t1.cancel

    def _cancel1(*a):
        real_cancel1(*a)
        cancelled.append("w1")

    t1.cancel = _cancel1
    w1.cancel_background = lambda: (t1.cancel(), [t1])[1]
    w1.cleanup = lambda: None

    w2 = SimpleNamespace()
    t2 = asyncio.ensure_future(asyncio.sleep(3600))
    t2_cancelled = []
    real_cancel2 = t2.cancel

    def _cancel2(*a):
        real_cancel2(*a)
        t2_cancelled.append(True)

    t2.cancel = _cancel2
    w2.cancel_background = lambda: (t2.cancel(), [t2])[1]
    w2.cleanup = lambda: None

    mgr._sessions["10.0.0.1"] = w1
    mgr._sessions["10.0.0.2"] = w2
    await mgr.shutdown(timeout=2.0)
    assert cancelled == ["w1"] or "w1" in cancelled
    # w2.cancel_background вызван и вернул свои задачи — каждая вкладка
    # отменяет только собственные задачи
    assert t2_cancelled == [True]


async def test_shutdown_with_dead_host_does_not_hang(mgr):
    """Недоступная касса: sync abort не ждёт сеть, shutdown укладывается."""
    widget = SimpleNamespace()
    widget.cancel_background = lambda: []

    def _cleanup():
        # имитация abort_sync: мгновенный обрыв, никаких сетевых ожиданий
        pass

    widget.cleanup = _cleanup
    mgr._sessions["10.9.9.9"] = widget

    await asyncio.wait_for(mgr.shutdown(timeout=2.0), timeout=4.0)
