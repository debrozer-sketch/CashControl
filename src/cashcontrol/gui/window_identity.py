"""Идентичность окон в панели задач: свой AppUserModelID у каждого окна.

Процесс выставляет себе AUMID при старте (src/cashcontrol/main.py), и все
его окна собираются панелью задач в одну группу: клик по кнопке активирует
последнее сфокусированное окно — часто редактор БД или VNC, а не
программу. AUMID на уровне окна (SHGetPropertyStoreForWindow) разделяет
группы: у программы своя кнопка, у инструментов свои, каждая с иконкой
приложения из вшитого ресурса.

pywin32 (propsys) заменён прямым вызовом через ctypes. Прежняя попытка
ручного вызова падала с E_NOINTERFACE по известной причине: restype
по умолчанию (c_int) усекает 64-битный указатель интерфейса, и QI
получает мусор. Здесь указатель объявлен явно, плюс честная таблица
виртуальных методов IPropertyStore.
"""

from __future__ import annotations

import ctypes
import sys
from ctypes import POINTER, byref, c_ushort, c_void_p, cast, create_unicode_buffer, wintypes
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from PySide6.QtWidgets import QWidget

_HRESULT = ctypes.HRESULT
_WFunc = ctypes.WINFUNCTYPE


class _GUID(ctypes.Structure):
    _fields_ = [
        ("Data1", wintypes.DWORD),
        ("Data2", wintypes.WORD),
        ("Data3", wintypes.WORD),
        ("Data4", ctypes.c_ubyte * 8),
    ]


def _guid(d1: int, d2: int, d3: int, tail: tuple[int, ...]) -> _GUID:
    return _GUID(d1, d2, d3, (ctypes.c_ubyte * 8)(*tail))


# {886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99} — IID_IPropertyStore
IID_IPROPERTYSTORE = _guid(
    0x886D8EEB, 0x8CF2, 0x4446,
    (0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99),
)
# PKEY_AppUserModel_ID: fmtid {9F4C2855-9F79-4B39-A8D0-E1D42DDED7DA}, pid 5
_PKEY_FMTID = _guid(
    0x9F4C2855, 0x9F79, 0x4B39,
    (0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xDE, 0xD7, 0xDA),
)


class _PROPERTYKEY(ctypes.Structure):
    _fields_ = [("fmtid", _GUID), ("pid", wintypes.DWORD)]


class _PROPVARIANT(ctypes.Structure):
    class _U(ctypes.Union):
        _fields_ = [("pwszVal", wintypes.LPWSTR), ("lVal", wintypes.LONG)]

    _fields_ = [
        ("vt", c_ushort),
        ("wReserved1", c_ushort),
        ("wReserved2", c_ushort),
        ("wReserved3", c_ushort),
        ("u", _U),
    ]


_VT_LPWSTR = 31

# Слоты IPropertyStore: 0-2 — IUnknown, 3 GetCount, 4 GetAt,
# 5 GetValue, 6 SetValue, 7 Commit.
_SetValue = _WFunc(_HRESULT, c_void_p, POINTER(_PROPERTYKEY), POINTER(_PROPVARIANT))
_Commit = _WFunc(_HRESULT, c_void_p)
_Release = _WFunc(wintypes.ULONG, c_void_p)

_VTablePtr = POINTER(POINTER(c_void_p))


def _vtable(store: c_void_p) -> _VTablePtr:
    """Таблица виртуальных методов COM-интерфейса."""
    vtbl_addr = cast(store, POINTER(c_void_p)).contents.value
    return cast(vtbl_addr, _VTablePtr)


def set_window_aumid(widget: QWidget, aumid: str) -> bool:
    """Присвоить окну собственный AppUserModelID.

    Вызывать после создания окна и до show(): панель задач читает
    свойство при появлении окна. Возвращает True, если свойство записано;
    ошибка не фатальна — окно просто останется в группе процесса.
    """
    if sys.platform != "win32":
        return False
    hwnd = int(widget.winId())
    if not hwnd:
        return False

    shell32 = ctypes.windll.shell32
    shell32.SHGetPropertyStoreForWindow.restype = _HRESULT
    shell32.SHGetPropertyStoreForWindow.argtypes = [
        wintypes.HWND, POINTER(_GUID), POINTER(c_void_p),
    ]

    store = c_void_p()
    try:
        hr = shell32.SHGetPropertyStoreForWindow(
            wintypes.HWND(hwnd), byref(IID_IPROPERTYSTORE), byref(store)
        )
    except (OSError, AttributeError):
        return False
    if hr != 0 or not store.value:
        return False

    text = create_unicode_buffer(aumid)
    try:
        tbl = _vtable(store)
        release = _Release(cast(tbl[2], c_void_p).value)
        try:
            set_value = _SetValue(cast(tbl[6], c_void_p).value)
            commit = _Commit(cast(tbl[7], c_void_p).value)

            key = _PROPERTYKEY(fmtid=_PKEY_FMTID, pid=5)
            var = _PROPVARIANT()
            var.vt = _VT_LPWSTR
            var.u.pwszVal = cast(text, wintypes.LPWSTR)

            if set_value(store, byref(key), byref(var)) != 0:
                return False
            return commit(store) == 0
        finally:
            release(store)
    except (OSError, IndexError, ValueError):
        return False
