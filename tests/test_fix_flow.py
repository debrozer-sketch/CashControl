"""Цепочка кнопки «Исправить» от нажатия до перечитывания панелей.

Механизм исправления был проверен по модулю `fixes.py`, но весь путь в
интерфейсе — без единого теста: нажатие, план, подтверждение, запись,
принудительное перечитывание. Ошибка в любом из этих шагов выглядела бы для
оператора одинаково: «нажал — ничего не произошло».

Особое внимание двум вещам, которые легко потерять:

- `load_info(force=True)` после успешной записи. Без него панели продолжают
  показывать и проблему, и старое значение рядом.
- `plan() is None`. Кнопка может остаться на панели от прошлого сбора, а
  исправлять уже нечего.
"""

from __future__ import annotations

import pytest

pytest.importorskip("PySide6")

from PySide6.QtWidgets import QWidget


@pytest.fixture
def widget_with_session(monkeypatch, qapp):
    """Виджет сессии с подменёнными планом, записью и уведомлениями.

    ``qapp`` обязателен: виджет создаётся через ``__new__`` в обход
    ``__init__``, и без экземпляра QApplication Qt падает при сборке.
    """
    from cashcontrol.gui import fix_flow as mod
    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    widget = CashSessionWidget.__new__(CashSessionWidget)
    QWidget.__init__(widget)
    widget._ip = "10.0.0.9"
    widget._cash_type = "pos"
    widget._fix_busy = False
    widget._fix_plan = None
    widget._fix_id = ""
    widget._info_loaded = False
    widget.calls: list = []

    class _Session:
        is_connected = True
        host = "10.0.0.9"

    widget._session = _Session()


    class _Fix:
        id = "drawer_close"
        title = "Денежный ящик"
        effect_note = ""

        def __init__(self, plan, result):
            self._plan = plan
            self._result = result

        async def plan(self, session):
            widget.calls.append("plan")
            return self._plan

        async def apply(self, session):
            widget.calls.append("apply")
            return self._result

    def _install(plan, result):
        fix = _Fix(plan, result)
        monkeypatch.setattr(mod, "get_info_collector", lambda: None, raising=False)
        return fix

    widget._install_fix = _install
    return widget


def _plan(before="true", after="false", effect=""):
    from cashcontrol.internal.fixer import FixPlan

    return FixPlan(
        fix_id="drawer_close",
        title="Денежный ящик",
        before=before,
        after=after,
        sql="UPDATE ...;",
        effect=effect,
    )


def _result(applied=True, message="Денежный ящик: true → false"):
    from cashcontrol.internal.fixer import FixResult

    return FixResult(
        fix_id="drawer_close",
        applied=applied,
        before="true",
        after="false",
        message=message,
    )


# ── _prepare_fix ───────────────────────────────────────────────────────


async def test_prepare_stores_the_plan_and_defers_the_dialog(widget_with_session, monkeypatch):
    """Диалог показывается из Qt-слота, а не из задачи.

    `feedback.confirm` внутри asyncio-колбэка роняет вложенный Qt-цикл,
    поэтому подготовка только считает план и возвращается в Qt через
    `singleShot`.
    """
    from cashcontrol.core.info import fixes as fixes_mod
    from cashcontrol.gui import fix_flow as mod

    widget = widget_with_session
    widget._install_fix(_plan(), _result())

    shown: list[str] = []
    monkeypatch.setattr(
        mod.QTimer, "singleShot", staticmethod(lambda _ms, cb: shown.append(cb.__name__))
    )
    monkeypatch.setattr(fixes_mod, "get_fix", lambda _id: widget._install_fix(_plan(), _result()))

    await widget._prepare_fix("drawer_close")

    assert widget._fix_plan is not None
    assert shown == ["_confirm_fix"], (
        "подтверждение должно показываться из Qt-слота, а не из корутины"
    )


async def test_prepare_releases_the_flag_when_there_is_nothing_to_fix(
    widget_with_session, monkeypatch
):
    """План пуст — кнопка не должна остаться заблокированной навсегда."""
    from cashcontrol.core.info import fixes as fixes_mod

    widget = widget_with_session
    widget._install_fix(None, _result())
    monkeypatch.setattr(fixes_mod, "get_fix", lambda _id: widget._install_fix(None, _result()))

    await widget._prepare_fix("drawer_close")

    assert widget._fix_busy is False, (
        "при пустом плане блокировка осталась: следующее нажатие было бы "
        "проигнорировано, и кнопка выглядела бы нерабочей"
    )
    assert widget._fix_plan is None


async def test_prepare_releases_the_flag_without_a_session(
    widget_with_session, monkeypatch
):
    from cashcontrol.core.info import fixes as fixes_mod

    widget = widget_with_session
    widget._session = None
    widget._install_fix(_plan(), _result())
    monkeypatch.setattr(fixes_mod, "get_fix", lambda _id: widget._install_fix(_plan(), _result()))

    await widget._prepare_fix("drawer_close")

    assert widget._fix_busy is False


async def test_apply_forces_a_reread_after_a_successful_write(
    widget_with_session, monkeypatch
):
    """После записи панели обязаны перечитаться.

    Без `force=True` сбор отдаёт кэш, и на экране остаётся и проблема, и
    прежнее значение.
    """
    from cashcontrol.core.info import fixes as fixes_mod

    widget = widget_with_session
    forced: list[bool] = []

    async def _load(force=False):
        forced.append(force)
        widget.calls.append("load_info")

    monkeypatch.setattr(fixes_mod, "get_fix", lambda _id: widget._install_fix(_plan(), _result()))
    monkeypatch.setattr(widget, "load_info", _load)

    await widget._apply_fix("drawer_close", "true")

    assert forced == [True], (
        "после записи панели не перечитались: оператор увидел бы прежнее "
        "значение рядом с проблемой"
    )
    assert widget._fix_busy is False


async def test_apply_does_not_reread_when_the_write_failed(
    widget_with_session, monkeypatch
):
    """Неудачная запись не перечитывает: перечитывать нечего."""
    from cashcontrol.core.info import fixes as fixes_mod

    widget = widget_with_session
    forced: list[bool] = []

    async def _load(force=False):
        forced.append(force)

    monkeypatch.setattr(
        fixes_mod,
        "get_fix",
        lambda _id: widget._install_fix(_plan(), _result(applied=False, message="отказ")),
    )
    monkeypatch.setattr(widget, "load_info", _load)

    await widget._apply_fix("drawer_close", "true")

    assert forced == [], "после неудачной записи перечитывание не нужно"


async def test_apply_releases_the_flag_even_when_the_write_raises(
    widget_with_session, monkeypatch
):
    """Исключение из записи не должно оставить кнопку заблокированной."""
    from cashcontrol.core.info import fixes as fixes_mod

    class _Raising:
        id = "drawer_close"
        title = "Денежный ящик"
        effect_note = ""

        async def plan(self, session):
            return _plan()

        async def apply(self, session):
            raise RuntimeError("SSH отвалился")

    widget = widget_with_session
    monkeypatch.setattr(fixes_mod, "get_fix", lambda _id: _Raising())

    await widget._apply_fix("drawer_close", "true")

    assert widget._fix_busy is False, (
        "после исключения блокировка осталась: кнопка перестала бы работать "
        "до перезапуска программы"
    )


# ── Блокировка повторного нажатия ──────────────────────────────────────


async def test_second_click_while_busy_is_ignored(widget_with_session, monkeypatch):
    """Два подтверждения на одну кассу означали бы две записи."""
    from cashcontrol.core.info import fixes as fixes_mod
    from cashcontrol.gui import fix_flow as mod

    widget = widget_with_session
    widget._fix_busy = True
    monkeypatch.setattr(
        fixes_mod, "get_fix", lambda _id: pytest.fail("план не должен считаться повторно")
    )
    monkeypatch.setattr(
        mod, "spawn", lambda *a: pytest.fail("задача не должна создаваться повторно")
    )

    widget._on_fix_requested("drawer_close")

    assert widget.calls == []


async def test_confirm_declining_releases_the_flag(widget_with_session, monkeypatch):
    """Отказ оператора — не зависшая кнопка."""
    from cashcontrol.gui import fix_flow as mod

    widget = widget_with_session
    widget._fix_plan = _plan()
    widget._fix_busy = True
    monkeypatch.setattr(mod.feedback, "confirm", lambda *a, **k: False)
    monkeypatch.setattr(
        mod, "spawn", lambda *a: pytest.fail("после отказа запись не должна начинаться")
    )

    widget._confirm_fix()

    assert widget._fix_busy is False
    assert widget._fix_plan is None


async def test_confirm_accepting_starts_the_write(widget_with_session, monkeypatch):
    from cashcontrol.gui import fix_flow as mod

    widget = widget_with_session
    widget._fix_plan = _plan()
    widget._fix_busy = True
    monkeypatch.setattr(mod.feedback, "confirm", lambda *a, **k: True)
    started: list = []
    monkeypatch.setattr(mod, "spawn", lambda coro: started.append(coro) or coro.close())

    widget._confirm_fix()

    assert started, "после подтверждения запись не началась"
    assert widget._fix_busy is True, (
        "блокировку надо снимать после записи, а не до: повторное нажатие "
        "между подтверждением и записью прошло бы"
    )


def test_confirmation_shows_the_plan_and_the_effect(widget_with_session, monkeypatch):
    """В окне обязаны быть адрес, «было/станет» и срок вступления в силу.

    Для DNS правка вступает в силу после перезагрузки кассы. Без этой строки
    оператор увидел бы «исправлено» и счёл бы, что резолвер уже сменился.
    """
    from cashcontrol.gui import fix_flow as mod

    widget = widget_with_session
    widget._fix_plan = _plan(effect="Вступит в силу после полной перезагрузки кассы.")
    widget._fix_busy = True
    seen: dict = {}

    def _confirm(title, text, **kwargs):
        seen["title"] = title
        seen["text"] = text
        return False

    monkeypatch.setattr(mod.feedback, "confirm", _confirm)
    monkeypatch.setattr(mod, "spawn", lambda coro: coro.close())

    widget._confirm_fix()

    assert widget._ip in seen["text"], "в окне нет адреса кассы"
    assert "true" in seen["text"] and "false" in seen["text"], (
        "в окне нет плана «было → станет»"
    )
    assert "перезагруз" in seen["text"].lower(), (
        "в окне нет срока вступления в силу: для DNS он после перезагрузки"
    )

