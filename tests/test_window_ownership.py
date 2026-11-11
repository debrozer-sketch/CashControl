"""Самостоятельные окна инструментов с собственной группой в панели задач.

Первый вариант правил (владеемые диалоги) связал окна БД и VNC с
программой: их нельзя было закрыть отдельно, а сворачивание программы
утаскивало инструменты вниз. Правильное поведение: окна independent —
своя кнопка в панели задач, независимые сворачивание и закрытие, при
этом своя группа (AppUserModelID на уровне окна) и вшитая иконка, чтобы
клики по панели задач вели туда, куда пользователь целится.
"""

from __future__ import annotations

import os
import sys

import pytest

pytest.importorskip("PySide6")

from PySide6.QtCore import Qt


def _mask(flags) -> Qt.WindowType:
    return flags & Qt.WindowType.WindowType_Mask


def test_db_viewer_window_is_independent(qapp, monkeypatch):
    """Окно БД — Qt.Window без владельца: закрывается и сворачивается сам."""
    from cashcontrol.builtin.db_viewer import widget as widget_mod

    # таймер _connect глушится: настоящий тест подключал бы воркер к
    # фиктивному хосту, и QThread, переживший тест, ронял интерпретатор
    monkeypatch.setattr(
        widget_mod.QTimer, "singleShot",
        staticmethod(lambda *a, **k: None))

    win = widget_mod.PostgresToolWindow('h', 5432, 'u', ['p'])

    assert _mask(win.windowFlags()) == Qt.WindowType.Window, (
        "окно БД не самостоятельное: свернётся вместе с программой")
    assert win.parent() is None, "у окна БД владелец — свернётся вместе с ним"


def test_vnc_client_window_is_independent(qapp):
    """VNC-вьювер — Qt.Window без владельца."""
    from cashcontrol.builtin.vnc.vnc_preview import VncClientWindow

    win = VncClientWindow('127.0.0.1')

    assert _mask(win.windowFlags()) == Qt.WindowType.Window, (
        "VNC не самостоятельное: свернётся вместе с программой")
    assert win.parent() is None, "у VNC владелец — свернётся вместе с ним"


@pytest.mark.skipif(sys.platform != "win32", reason="только Windows")
@pytest.mark.skipif(
    os.environ.get("QT_QPA_PLATFORM") == "offscreen",
    reason="тесту нужен реальный оконный сервер (win32-свойства окна)",
)
def test_set_window_aumid_writes_the_property(qapp):
    """AUMID окна записывается реально, а не молча проглатывается.

    Идентификация через ctypes возвращала E_NOINTERFACE; живая проверка
    через pywin32 ловит регрессии интерфейса и зависимостей propsys.
    """
    from PySide6.QtWidgets import QMainWindow

    from cashcontrol.gui.window_identity import set_window_aumid

    host = QMainWindow()
    assert set_window_aumid(host, 'CashControlTeam.CashControl') is True


def test_toolbar_holds_a_reference_to_the_db_window(qapp, monkeypatch):
    """Окно БД без Python-ссылки уничтожается GC — вспышка и исчезновение.

    Регрессия: слот toolbar держал окно в локальной переменной; после
    выхода из слота PySide собирал обёртку, и C++-окно умирало прямо на
    экране. Реестр обязан держать сильную ссылку до destroyed.
    """
    from cashcontrol.builtin.db_viewer import widget as widget_mod
    from cashcontrol.gui import toolbar as toolbar_mod

    monkeypatch.setattr(
        widget_mod.QTimer, "singleShot",
        staticmethod(lambda *a, **k: None))

    win = widget_mod.PostgresToolWindow('h', 5432, 'u', ['p'])
    win.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose)
    toolbar_mod._hold_tool_window(win)
    try:
        assert win in toolbar_mod._TOOL_WINDOWS, (
            "реестр не держит окно: GC убьёт его после выхода из слота")
    finally:
        toolbar_mod._TOOL_WINDOWS.remove(win)
