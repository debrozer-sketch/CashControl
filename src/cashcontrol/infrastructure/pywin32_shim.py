"""Шим pywin32: минимальные win32api/win32con/win32gui/win32print.

Единственный потребитель pywin32 в зависимостях — qframelesswindow
(приходит вместе с qfluentwidgets): десять функций и десяток констант.
Ради этого тащить pywin32 целиком (450+ файлов, 10 МБ) не нужно.

Функции реализованы прямыми вызовами user32/gdi32 через ctypes.
Шим не затеняет настоящий pywin32: finder добавляется В КОНЕЦ
sys.meta_path, поэтому в dev-окружении с установленным pywin32
работают настоящие модули, а шим включается только там, где pywin32
не установлен (дистрибутив).
"""

from __future__ import annotations

import importlib.abc
import importlib.machinery
import sys
import types
from ctypes import Structure, byref, c_long, sizeof, windll, wintypes

_NAMES = ("win32api", "win32con", "win32gui", "win32print")


class _RECT(Structure):
    _fields_ = [
        ("left", c_long), ("top", c_long),
        ("right", c_long), ("bottom", c_long),
    ]


class _MONITORINFO(Structure):
    _fields_ = [
        ("cbSize", wintypes.DWORD),
        ("rcMonitor", _RECT),
        ("rcWork", _RECT),
        ("dwFlags", wintypes.DWORD),
    ]


class _POINT(Structure):
    _fields_ = [("x", c_long), ("y", c_long)]


class _WINDOWPLACEMENT(Structure):
    _fields_ = [
        ("length", wintypes.UINT),
        ("flags", wintypes.UINT),
        ("showCmd", wintypes.UINT),
        ("ptMinPosition", _POINT),
        ("ptMaxPosition", _POINT),
        ("rcNormalPosition", _RECT),
    ]


def _make_win32con() -> types.ModuleType:
    mod = types.ModuleType("win32con")
    mod.HTCAPTION = 2
    mod.LOGPIXELSX = 88
    mod.LOGPIXELSY = 90
    mod.MONITOR_DEFAULTTONEAREST = 2
    mod.MONITOR_DEFAULTTOPRIMARY = 1
    mod.SC_MAXIMIZE = 0xF030
    mod.SC_MOVE = 0xF010
    mod.SC_RESTORE = 0xF120
    mod.SM_CXSIZEFRAME = 32
    mod.SM_CYSIZEFRAME = 33
    mod.SW_MAXIMIZE = 3
    mod.WM_LBUTTONUP = 0x0202
    mod.WM_SYSCOMMAND = 0x0112
    return mod


def _rect_tuple(rc: _RECT) -> tuple[int, int, int, int]:
    return (rc.left, rc.top, rc.right, rc.bottom)


def _make_win32api() -> types.ModuleType:
    mod = types.ModuleType("win32api")
    user32 = windll.user32

    mod.GetSystemMetrics = user32.GetSystemMetrics

    def _monitor_from_window(hwnd: int, flags: int) -> int:
        return user32.MonitorFromWindow(wintypes.HWND(hwnd), wintypes.DWORD(flags))

    def _get_monitor_info(hmonitor: int) -> dict:
        info = _MONITORINFO()
        info.cbSize = sizeof(_MONITORINFO)
        if not user32.GetMonitorInfoW(wintypes.HANDLE(hmonitor), byref(info)):
            return {}
        return {
            "Monitor": _rect_tuple(info.rcMonitor),
            "Work": _rect_tuple(info.rcWork),
            "Flags": info.dwFlags,
        }

    def _send_message(hwnd: int, message: int, wparam: int, lparam: int) -> int:
        return user32.SendMessageW(
            wintypes.HWND(hwnd), wintypes.UINT(message),
            wintypes.WPARAM(wparam), wintypes.LPARAM(lparam),
        )

    mod.MonitorFromWindow = _monitor_from_window
    mod.GetMonitorInfo = _get_monitor_info
    mod.SendMessage = _send_message
    return mod


def _make_win32gui() -> types.ModuleType:
    mod = types.ModuleType("win32gui")
    user32 = windll.user32

    def _find_window(cls_name: str | None, title: str | None) -> int:
        result = user32.FindWindowW(cls_name, title)
        return result or 0

    def _get_dc(hwnd: int) -> int:
        return user32.GetDC(wintypes.HWND(hwnd)) or 0

    def _release_dc(hwnd: int, hdc: int) -> int:
        return user32.ReleaseDC(wintypes.HWND(hwnd), wintypes.HDC(hdc))

    def _get_window_rect(hwnd: int) -> tuple[int, int, int, int] | tuple[()]:
        rc = _RECT()
        if not user32.GetWindowRect(wintypes.HWND(hwnd), byref(rc)):
            return ()
        return _rect_tuple(rc)

    def _get_window_placement(hwnd: int) -> tuple | None:
        placement = _WINDOWPLACEMENT()
        placement.length = sizeof(_WINDOWPLACEMENT)
        if not user32.GetWindowPlacement(wintypes.HWND(hwnd), byref(placement)):
            return None
        return (
            placement.flags,
            placement.showCmd,
            (placement.ptMinPosition.x, placement.ptMinPosition.y),
            (placement.ptMaxPosition.x, placement.ptMaxPosition.y),
            _rect_tuple(placement.rcNormalPosition),
        )

    def _post_message(hwnd: int, message: int, wparam: int, lparam: int) -> int:
        return user32.PostMessageW(
            wintypes.HWND(hwnd), wintypes.UINT(message),
            wintypes.WPARAM(wparam), wintypes.LPARAM(lparam),
        )

    mod.FindWindow = _find_window
    mod.GetDC = _get_dc
    mod.ReleaseDC = _release_dc
    mod.GetWindowRect = _get_window_rect
    mod.GetWindowPlacement = _get_window_placement
    mod.PostMessage = _post_message
    mod.ReleaseCapture = user32.ReleaseCapture
    return mod


def _make_win32print() -> types.ModuleType:
    mod = types.ModuleType("win32print")
    mod.GetDeviceCaps = windll.gdi32.GetDeviceCaps
    return mod


_BUILDERS = {
    "win32api": _make_win32api,
    "win32con": _make_win32con,
    "win32gui": _make_win32gui,
    "win32print": _make_win32print,
}


class _PyWin32ShimFinder(importlib.abc.MetaPathFinder):
    def find_spec(self, fullname, path=None, target=None):
        if fullname not in _NAMES:
            return None
        return importlib.util.spec_from_loader(fullname, _ShimLoader(fullname))


class _ShimLoader(importlib.abc.Loader):
    def __init__(self, fullname: str) -> None:
        self._fullname = fullname

    def create_module(self, spec):
        return _BUILDERS[self._fullname]()

    def exec_module(self, module) -> None:
        return None


_finder: _PyWin32ShimFinder | None = None


def install() -> None:
    """Зарегистрировать шим последним в sys.meta_path (idempotent).

    Последняя позиция гарантирует: настоящий pywin32, если установлен,
    находится раньше и шим не используется.
    """
    global _finder
    if _finder is not None:
        return
    _finder = _PyWin32ShimFinder()
    sys.meta_path.append(_finder)
