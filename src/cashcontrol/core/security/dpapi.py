"""DPAPI через ядро (cc-crypto в cashcore.pyd).

Кусок 2 порта: ctypes-реализация (_3, core/security/dpapi.py) заменена
парой из Rust-ядра. Контракт прежний: описание блоба «CashControl»,
дефолтная энтропия b"CashControl.keystore.v1", формат блоба
стандартный DPAPI — данные, запечатанные прежними версиями (win32crypt,
ctypes), расшифровываются без миграции, и наоборот.

protect бросает RuntimeError при отказе crypt32 (в _3 — OSError),
unprotect возвращает None при неверной энтропии/чужих данных/сбое —
вызывающий код решает, оставлять ли ключ открытым файлом.
"""

from __future__ import annotations

import platform

# Обратная совместимость: прежнее имя из encryption.py
_DPAPI_ENTROPY = b"CashControl.keystore.v1"

try:  # ленивый мост: стабится в тестах подменой sys.modules
    from cashcontrol.core.native import cashcore as _cashcore
except ImportError:  # pragma: no cover — без собранного pyd
    _cashcore = None


def dpapi_available() -> bool:
    return platform.system() == "Windows" and _cashcore is not None


def dpapi_protect(data: bytes, entropy: bytes = _DPAPI_ENTROPY) -> bytes:
    """Запечатать данные DPAPI текущего пользователя.

    Бросает RuntimeError при отказе crypt32.
    """
    if not dpapi_available():
        raise OSError("DPAPI доступен только на Windows")
    return _cashcore.dpapi_protect(data, entropy)


def dpapi_unprotect(blob: bytes, entropy: bytes = _DPAPI_ENTROPY) -> bytes | None:
    """Распаковать DPAPI-блоб. None — неверная энтропия/чужие данные/сбой."""
    if not dpapi_available() or not blob:
        return None
    return _cashcore.dpapi_unprotect(blob, entropy)
