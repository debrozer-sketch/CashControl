"""Волна 5: фоновые задачи и жизненный цикл владельцев.

Проверяется поведение: shutdown дожидается отменённых задач вкладок,
ошибка плана исправления не блокирует кнопки навсегда, fire-and-forget
задачи терминала держат ссылки и забирают исключения.
"""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

pytest.importorskip("PySide6")


@pytest.fixture(autouse=True)
def _reset_task_runner():
    """mgr.shutdown поднимает _shutting_down глобально: не тащить в следующие
    тесты — иначе их spawn молча отклоняется, и тесты виснут на ожидании."""
    from cashcontrol.infrastructure import task_runner

    task_runner._shutting_down = False
    yield
    task_runner.cancel_all()
    task_runner._shutting_down = False


# ── BG-01: shutdown SessionManager дожидается задач вкладок ──────────

def _mgr():
    from cashcontrol.gui.session_manager import SessionManager
    from cashcontrol.infrastructure.config_manager import ConfigManager

    m = SessionManager.__new__(SessionManager)
    m._config = ConfigManager()
    m._sessions = {}
    m._vnc_procs = {}
    m._ping_tasks = {}
    m._ping_statuses = {}
    m._active_ip = None
    return m


async def test_shutdown_awaits_widget_tasks_finishing_cleanup():
    """Задача вкладки, игнорирующая отмену 0.2 c в finally, должна
    завершиться ДО возврата shutdown: иначе quit() обрывает уборку."""
    mgr = _mgr()
    finally_done = asyncio.Event()

    async def _stubborn_info_task():
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            await asyncio.sleep(0.2)
            finally_done.set()
            raise

    task = asyncio.ensure_future(_stubborn_info_task())
    await asyncio.sleep(0.05)  # задача должна войти в await до отмены

    widget = SimpleNamespace()

    def _cancel_background():
        task.cancel()
        return [task]

    # контракт cancel_background: отменить и вернуть задачи для ожидания
    widget.cancel_background = _cancel_background
    widget.cleanup = lambda: None
    mgr._sessions["10.0.0.5"] = widget

    await mgr.shutdown(timeout=3.0)

    assert finally_done.is_set(), (
        "shutdown вернулся до фактического выхода задачи вкладки: "
        "QApplication.quit() оборвал бы её finally-очистку"
    )


async def test_shutdown_bounded_by_timeout_with_stuck_widget_task():
    """Зависшая задача не удерживает shutdown дольше timeout."""
    import time as _time

    mgr = _mgr()

    async def _never_dies():
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            await asyncio.sleep(3600)
            raise

    widget = SimpleNamespace()
    widget.cancel_background = lambda: [asyncio.ensure_future(_never_dies())]
    widget.cleanup = lambda: None
    mgr._sessions["10.0.0.5"] = widget

    started = _time.monotonic()
    await mgr.shutdown(timeout=0.3)
    elapsed = _time.monotonic() - started

    assert elapsed < 2.5, (
        f"shutdown занял {elapsed:.1f}s — потолок времени не работает"
    )


# ── BG-02: ошибка плана исправления не блокирует кнопки ──────────────

def _widget_for_fix():
    from PySide6.QtWidgets import QWidget

    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    w = CashSessionWidget.__new__(CashSessionWidget)
    QWidget.__init__(w)
    w._fix_busy = True
    w._fix_plan = None
    w._fix_id = None
    w._session = SimpleNamespace(is_connected=True)
    w._ip = "10.0.0.7"
    return w


async def test_prepare_fix_error_resets_busy_flag(qapp, monkeypatch):
    """SSH/psql-сбой при подготовке плана: _fix_busy сброшен, кнопки
    «Исправить» не остаются заблокированными навсегда."""
    from cashcontrol.gui.fix_flow import FixFlowMixin

    w = _widget_for_fix()

    class _BrokenFix:
        title = "Денежный ящик"

        async def plan(self, session):
            raise RuntimeError("psql недоступен")

    import cashcontrol.core.info.fixes as fixes_mod

    monkeypatch.setattr(fixes_mod, "get_fix", lambda cid: _BrokenFix())

    notified = []
    monkeypatch.setattr(
        "cashcontrol.gui.fix_flow.feedback.notify",
        lambda msg, **kw: notified.append(msg),
    )

    await FixFlowMixin._prepare_fix(w, "drawer_close")

    assert w._fix_busy is False, (
        "ошибка плана оставила _fix_busy=True — исправления на вкладке "
        "заблокированы до её пересоздания"
    )
    assert notified, "оператор не уведомлён о неудаче подготовки плана"
    assert w._fix_plan is None


async def test_prepare_fix_success_still_schedules_confirm(qapp, monkeypatch):
    """Исправление не сломано: валидный план доходит до подтверждения."""
    from cashcontrol.gui import fix_flow
    from cashcontrol.gui.fix_flow import FixFlowMixin

    w = _widget_for_fix()
    scheduled = []

    class _Plan:
        title = "Денежный ящик"
        before = "true"
        after = "false"
        effect = None

    class _OkFix:
        title = "Денежный ящик"

        async def plan(self, session):
            return _Plan()

    import cashcontrol.core.info.fixes as fixes_mod

    monkeypatch.setattr(fixes_mod, "get_fix", lambda cid: _OkFix())
    monkeypatch.setattr(fix_flow.QTimer, "singleShot",
                        lambda _ms, cb: scheduled.append(cb))

    await FixFlowMixin._prepare_fix(w, "drawer_close")

    assert scheduled, "подтверждение не запланировано после валидного плана"
    assert w._fix_busy is True, "busy сброшен до подтверждения — двойной запуск"


# ── BG-03: fire-and-forget задачи терминала ──────────────────────────

@pytest.fixture(scope="module")
def _terminal_core():
    import sys

    from cashcontrol.builtin.ssh_terminal_launcher import builtin_terminal_root

    root = builtin_terminal_root()
    if str(root) not in sys.path:
        sys.path.insert(0, str(root))
    from core import session as session_mod

    return session_mod


async def test_terminal_session_fire_keeps_reference_and_retrieves_exception(_terminal_core):
    """_fire удерживает задачу в реестре и забирает исключение: без этого
    сборщик мог убрать ожидающую I/O задачу, а ошибка давала
    «Task exception was never retrieved»."""
    _close_tasks = _terminal_core._close_tasks
    _fire = _terminal_core._fire

    async def _failing():
        await asyncio.sleep(0)
        raise RuntimeError("мертвое соединение")

    _fire(_failing())
    assert len(_close_tasks) == 1, "задача не удержана — сборщик может её убрать"

    await asyncio.sleep(0.05)
    # задача завершена: реестр вычищен, исключение забрано done-callback-ом
    # (иначе pytest-цикл получил бы «Task exception was never retrieved»)
    assert len(_close_tasks) == 0


async def test_terminal_session_fire_discards_clean_task(_terminal_core):
    _close_tasks = _terminal_core._close_tasks
    _fire = _terminal_core._fire

    async def _ok():
        await asyncio.sleep(0.01)

    _fire(_ok())
    await asyncio.sleep(0.05)
    assert len(_close_tasks) == 0, "успешная задача не вычищена из реестра"
