"""DPAPI через ctypes (core.security.dpapi) и замена pywin32.

Регрессии:
* win32crypt-блоб, созданный прежними версиями приложения, обязан
  расшифровываться ctypes-реализацией (и наоборот) — иначе обновление
  делает все сохранённые пароли нечитаемыми;
* неверная энтропия/чужой блоб → None, а не исключение;
* set_window_aumid через ctypes-COM: E_NOINTERFACE прежней попытки был
  вызван усечением указателя интерфейса дефолтным restype.
"""

from __future__ import annotations

import os
import platform

import pytest

from cashcontrol.core.security import dpapi


@pytest.mark.skipif(platform.system() != "Windows", reason="DPAPI — только Windows")
class TestDpapiCtypes:
    def test_round_trip(self):
        blob = dpapi.dpapi_protect(b"master-key-bytes")
        assert blob != b"master-key-bytes"
        assert dpapi.dpapi_unprotect(blob) == b"master-key-bytes"

    def test_wrong_entropy_returns_none(self):
        blob = dpapi.dpapi_protect(b"secret", entropy=b"other-entropy")
        assert dpapi.dpapi_unprotect(blob) is None
        assert dpapi.dpapi_unprotect(b"not-a-blob") is None
        assert dpapi.dpapi_unprotect(b"") is None

    def test_cross_compatible_with_win32crypt(self):
        """Блоб pywin32 читается ctypes и наоборот."""
        win32crypt = pytest.importorskip("win32crypt")
        # pywin32 → ctypes
        old_blob = win32crypt.CryptProtectData(
            b"legacy-key", "CashControl", dpapi._DPAPI_ENTROPY, None, None, 0
        )
        assert dpapi.dpapi_unprotect(old_blob) == b"legacy-key"
        # ctypes → pywin32
        new_blob = dpapi.dpapi_protect(b"new-key")
        _, data = win32crypt.CryptUnprotectData(
            new_blob, dpapi._DPAPI_ENTROPY, None, None, 0
        )
        assert data == b"new-key"


@pytest.mark.skipif(platform.system() != "Windows", reason="AUMID — только Windows")
@pytest.mark.skipif(
    os.environ.get("QT_QPA_PLATFORM") == "offscreen",
    reason="тесту нужен реальный оконный сервер (win32-свойства окна)",
)
def test_set_window_aumid_returns_true(qtbot):
    from PySide6.QtWidgets import QWidget

    from cashcontrol.gui.window_identity import set_window_aumid

    widget = QWidget()
    qtbot.addWidget(widget)
    widget.winId()  # материализовать нативный хендл
    assert set_window_aumid(widget, "CashControl.test.window") is True
