"""Шим pywin32 (infrastructure.pywin32_shim) без установленного pywin32.

qframelesswindow (через qfluentwidgets) импортирует win32api/win32con/
win32gui/win32print. Шим обязан закрывать этот контракт: реальные
функции user32/gdi32 возвращают корректные значения, константы
совпадают с win32con.

Модули строятся прямо билдерами шима: в dev-окружении настоящий
pywin32 установлен и обычный импорт всегда находит его раньше (finder
шима в конце sys.meta_path не затеняет), поэтому контракт проверяется
на уровне билдеров — в дистрибутиве это те же объекты.
"""

from __future__ import annotations

import os
import sys

import pytest

from cashcontrol.infrastructure import pywin32_shim

pytestmark = pytest.mark.skipif(
    sys.platform != "win32", reason="шим win32 API — только Windows"
)


@pytest.fixture()
def shim_modules():
    return {
        "win32api": pywin32_shim._make_win32api(),
        "win32con": pywin32_shim._make_win32con(),
        "win32gui": pywin32_shim._make_win32gui(),
        "win32print": pywin32_shim._make_win32print(),
    }


def test_finder_answers_only_shim_names():
    finder = pywin32_shim._PyWin32ShimFinder()
    assert finder.find_spec("win32api") is not None
    assert finder.find_spec("win32print") is not None
    assert finder.find_spec("win32crypt") is None
    assert finder.find_spec("os") is None


def test_constants_match_win32con(shim_modules):
    con = shim_modules["win32con"]
    assert con.HTCAPTION == 2
    assert con.LOGPIXELSX == 88
    assert con.SW_MAXIMIZE == 3
    assert con.WM_LBUTTONUP == 0x0202
    assert con.WM_SYSCOMMAND == 0x0112
    assert con.SC_MAXIMIZE == 0xF030
    assert con.MONITOR_DEFAULTTONEAREST == 2


def test_get_system_metrics(shim_modules):
    metrics = shim_modules["win32api"].GetSystemMetrics(
        shim_modules["win32con"].SM_CXSIZEFRAME
    )
    assert metrics >= 0


def test_monitor_roundtrip(shim_modules):
    api = shim_modules["win32api"]
    con = shim_modules["win32con"]
    monitor = api.MonitorFromWindow(0, con.MONITOR_DEFAULTTOPRIMARY)
    assert monitor
    info = api.GetMonitorInfo(monitor)
    assert len(info["Monitor"]) == 4
    assert len(info["Work"]) == 4


@pytest.mark.skipif(
    os.environ.get("QT_QPA_PLATFORM") == "offscreen",
    reason="тесту нужен реальный оконный сервер (win32-свойства окна)",
)
def test_get_window_placement_and_rect(shim_modules, qtbot):
    from PySide6.QtWidgets import QWidget

    gui = shim_modules["win32gui"]
    widget = QWidget()
    qtbot.addWidget(widget)
    widget.winId()
    hwnd = int(widget.winId())

    placement = gui.GetWindowPlacement(hwnd)
    assert placement is not None
    assert isinstance(placement[1], int)

    rect = gui.GetWindowRect(hwnd)
    assert len(rect) == 4
    assert rect[2] >= rect[0] and rect[3] >= rect[1]


@pytest.mark.skipif(
    os.environ.get("QT_QPA_PLATFORM") == "offscreen",
    reason="тесту нужен реальный оконный сервер (win32-свойства окна)",
)
def test_get_device_caps(shim_modules, qtbot):
    from PySide6.QtWidgets import QWidget

    gui = shim_modules["win32gui"]
    printer = shim_modules["win32print"]
    con = shim_modules["win32con"]
    widget = QWidget()
    qtbot.addWidget(widget)
    widget.winId()
    hwnd = int(widget.winId())

    hdc = gui.GetDC(hwnd)
    try:
        dpi = printer.GetDeviceCaps(hdc, con.LOGPIXELSX)
        assert 96 <= dpi <= 1000
    finally:
        gui.ReleaseDC(hwnd, hdc)


def test_send_message_and_release_capture(shim_modules, qtbot):
    from PySide6.QtWidgets import QWidget

    api = shim_modules["win32api"]
    gui = shim_modules["win32gui"]
    shim_modules["win32con"]
    widget = QWidget()
    qtbot.addWidget(widget)
    widget.winId()
    hwnd = int(widget.winId())

    assert gui.ReleaseCapture() in (0, 1)
    result = api.SendMessage(hwnd, 0x0018, 0, 0)  # WM_QUERYENDSESSION-нейтральный
    assert isinstance(result, int)
