"""Подсказки при зажатом Ctrl: строка-шпаргалка под панелью инструментов.

Бейджи поверх кнопок не прижились (мелко, перекрывают иконки, обрезаются)
— вместо них HotkeyHintLegend: одна строка со всеми хоткеями, единый
кегль, ничего не перекрывается.
"""

import os

import pytest
from PySide6.QtCore import Qt
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QMainWindow


def _press_key(qapp, widget, key, modifiers=Qt.KeyboardModifier.NoModifier):
    QTest.keyPress(widget, key, modifiers)
    QTest.keyRelease(widget, key, modifiers)


def test_legend_lists_all_shortcuts(qapp):
    """Шпаргалка содержит клавиши и действия одной строкой."""
    from cashcontrol.gui.hotkey_hints import LEGEND_ITEMS, HotkeyHintLegend

    legend = HotkeyHintLegend()
    assert legend._label.textFormat() == Qt.TextFormat.RichText
    text = legend._label.text()
    plain = text.replace('&nbsp;', ' ').replace('&ndash;', '-')
    import re

    plain = re.sub(r'<[^>]+>', '', plain)
    for key, action in LEGEND_ITEMS:
        assert key in plain and action in plain, (
            f"«{key} — {action}» нет в шпаргалке")


def test_controller_toggles_on_ctrl(qapp):
    """Зажатие/отпускание Ctrl включает и выключает подсказку."""
    from cashcontrol.gui.hotkey_hints import HotkeyHintController

    got: list[tuple[bool, bool]] = []
    ctl = HotkeyHintController(qapp)
    ctl.hints_toggled.connect(lambda on, shift: got.append((on, shift)))

    win = QMainWindow()
    QTest.keyPress(win, Qt.Key.Key_Control)
    QTest.keyRelease(win, Qt.Key.Key_Control)

    assert got == [(True, False), (False, False)], got


def test_controller_tracks_shift_state(qapp):
    """Ctrl+Shift доходит до получателя как (True, True)."""
    from cashcontrol.gui.hotkey_hints import HotkeyHintController

    got: list[tuple[bool, bool]] = []
    ctl = HotkeyHintController(qapp)
    ctl.hints_toggled.connect(lambda on, shift: got.append((on, shift)))

    win = QMainWindow()
    QTest.keyPress(win, Qt.Key.Key_Control)
    QTest.keyPress(win, Qt.Key.Key_Shift)
    QTest.keyRelease(win, Qt.Key.Key_Shift)
    QTest.keyRelease(win, Qt.Key.Key_Control)

    assert got == [(True, False), (True, True), (True, False), (False, False)], got


@pytest.mark.skipif(
    os.environ.get("QT_QPA_PLATFORM") == "offscreen",
    reason="тесту нужен реальный оконный сервер (win32-свойства окна)",
)
def test_legend_show_under_positions_below_anchor(qapp):
    """Шпаргалка появляется под панелью и не вылезает за окно."""
    from cashcontrol.gui.hotkey_hints import HotkeyHintLegend

    host = QMainWindow()
    host.resize(1100, 600)
    host.show()
    legend = HotkeyHintLegend(host)
    toolbar = QMainWindow() if False else host
    legend.show_under(toolbar)

    assert not legend.isHidden()
    # Панель — узкая полоса на всю ширину окна: anchor в (0, 0),
    # шпаргалка — сразу под ней с отступом.
    assert legend.y() >= toolbar.height()
    assert legend.x() >= 8
    assert legend.x() + legend.width() <= host.width()


def test_legend_hidden_by_default(qapp):
    """До зажатия Ctrl шпаргалка не мешает."""
    from cashcontrol.gui.hotkey_hints import HotkeyHintLegend

    legend = HotkeyHintLegend()
    assert legend.isHidden()
