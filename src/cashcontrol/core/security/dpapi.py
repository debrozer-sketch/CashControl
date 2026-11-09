"""DPAPI (CryptProtectData/CryptUnprotectData) через ctypes.

Замена pywin32 (win32crypt): приложения нужна ровно пара функций
crypt32, а вся pywin32 ради них — сотни файлов и 10 МБ. Формат блоба
DPAPI стандартный, поэтому данные, запечатанные прежними версиями
через win32crypt, расшифровываются без миграции, и наоборот.

Совместимость вызовов с прежним кодом: описание «CashControl» и
дополнительная энтропия передаются так же, как в win32crypt.
"""

from __future__ import annotations

import ctypes
import platform
from ctypes import POINTER, byref, c_ulong, c_void_p, create_string_buffer, wintypes

_DATA_DESCR = "CashControl"

# Обратная совместимость: прежнее имя из encryption.py
_DPAPI_ENTROPY = b"CashControl.keystore.v1"


class _BLOB(ctypes.Structure):
    _fields_ = [("cbData", c_ulong), ("pbData", c_void_p)]


def _blob_of(data: bytes) -> tuple[_BLOB, ctypes.Array]:
    buf = create_string_buffer(data, len(data))
    return _BLOB(len(data), ctypes.cast(buf, c_void_p)), buf


_kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
_kernel32.LocalFree.restype = c_void_p
_kernel32.LocalFree.argtypes = [c_void_p]
_crypt32 = ctypes.WinDLL("crypt32", use_last_error=True)
_crypt32.CryptProtectData.argtypes = [
    POINTER(_BLOB), wintypes.LPCWSTR, POINTER(_BLOB), c_void_p, c_void_p,
    wintypes.DWORD, POINTER(_BLOB),
]
_crypt32.CryptUnprotectData.argtypes = [
    POINTER(_BLOB), POINTER(wintypes.LPCWSTR), POINTER(_BLOB), c_void_p,
    c_void_p, wintypes.DWORD, POINTER(_BLOB),
]
_crypt32.CryptProtectData.restype = wintypes.BOOL
_crypt32.CryptUnprotectData.restype = wintypes.BOOL


def dpapi_available() -> bool:
    return platform.system() == "Windows"


def dpapi_protect(data: bytes, entropy: bytes = _DPAPI_ENTROPY) -> bytes:
    """Запечатать данные DPAPI текущего пользователя.

    Бросает OSError при отказе crypt32 — вызывающий код решает,
    оставлять ли ключ открытым файлом.
    """
    if not dpapi_available():
        raise OSError("DPAPI доступен только на Windows")
    in_blob, _in_buf = _blob_of(data)
    entropy_blob, _entropy_buf = _blob_of(entropy)
    out_blob = _BLOB()
    ok = _crypt32.CryptProtectData(
        byref(in_blob),
        _DATA_DESCR,
        byref(entropy_blob),
        None,
        None,
        0,
        byref(out_blob),
    )
    if not ok:
        raise OSError(f"CryptProtectData failed: {ctypes.get_last_error()}")
    try:
        out = ctypes.string_at(out_blob.pbData, out_blob.cbData)
    finally:
        _kernel32.LocalFree(out_blob.pbData)
    return out


def dpapi_unprotect(blob: bytes, entropy: bytes = _DPAPI_ENTROPY) -> bytes | None:
    """Распаковать DPAPI-блоб. None — неверная энтропия/чужие данные/сбой."""
    if not dpapi_available() or not blob:
        return None
    in_blob, _in_buf = _blob_of(blob)
    entropy_blob, _entropy_buf = _blob_of(entropy)
    out_blob = _BLOB()
    descr = wintypes.LPCWSTR()
    ok = _crypt32.CryptUnprotectData(
        byref(in_blob),
        byref(descr),
        byref(entropy_blob),
        None,
        None,
        0,
        byref(out_blob),
    )
    if not ok:
        return None
    try:
        return ctypes.string_at(out_blob.pbData, out_blob.cbData)
    except (OSError, ValueError):
        return None
    finally:
        _kernel32.LocalFree(out_blob.pbData)
