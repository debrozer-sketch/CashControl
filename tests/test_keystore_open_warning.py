"""Открытый ключ шифрования не должен молчать.

Если ни DPAPI, ни keyring недоступны, Fernet-ключ лежит открытым base64
в data/.keystore: любой, кто читает файлы пользователя, расшифровывает
пароли. Это осознанный фолбэк, но пользователь о нём не знает, пока
программа не скажет. Состояние открыто в EncryptionManager.key_is_open,
предупреждение показывается один раз за запуск при открытии настроек.
"""

from __future__ import annotations

import pytest

pytest.importorskip("PySide6")


@pytest.fixture
def manager(tmp_path, monkeypatch):
    """EncryptionManager с keystore во временном каталоге."""
    from cashcontrol.core.security import encryption
    from cashcontrol.infrastructure import path_resolver

    keystore = tmp_path / ".keystore"
    monkeypatch.setattr(
        path_resolver, "get_keystore_file", lambda: keystore, raising=False
    )
    monkeypatch.setattr(
        encryption, "get_keystore_file", lambda: keystore, raising=False
    )
    encryption.EncryptionManager._reset_singleton()
    yield encryption.EncryptionManager, keystore, monkeypatch
    encryption.EncryptionManager._reset_singleton()


def test_plaintext_fallback_is_reported_as_open(manager, monkeypatch):
    import cashcontrol.core.security.encryption as enc
    _mgr_cls, _keystore, monkeypatch = manager
    monkeypatch.setattr(enc, "dpapi_available", lambda: False)
    monkeypatch.setattr(enc, "_keyring_available", lambda: False)

    mgr = _mgr_cls()
    assert _keystore.exists()
    assert mgr.key_is_open is True


def test_dpapi_sealed_key_is_not_open(manager, monkeypatch):
    import cashcontrol.core.security.encryption as enc
    _mgr_cls, _keystore, monkeypatch = manager
    monkeypatch.setattr(enc, "dpapi_available", lambda: True)
    monkeypatch.setattr(enc, "_keyring_available", lambda: False)

    monkeypatch.setattr(
        enc, "dpapi_protect", lambda data, *a, **kw: b"sealed:" + data
    )
    monkeypatch.setattr(
        enc,
        "dpapi_unprotect",
        lambda blob, *a, **kw: (
            blob.removeprefix(b"sealed:") if blob.startswith(b"sealed:") else None
        ),
    )

    mgr = _mgr_cls()
    assert mgr.key_is_open is False
    assert _keystore.read_bytes().startswith(b"sealed:")


def test_warning_shown_once_per_session(manager, qapp, monkeypatch):
    """Предупреждение об открытом ключе показывается один раз за запуск."""
    import cashcontrol.core.security.encryption as enc
    from cashcontrol.gui.dialogs.settings import tab_general
    from cashcontrol.gui.notification_manager import Level

    _mgr_cls, _keystore, monkeypatch = manager
    monkeypatch.setattr(enc, "dpapi_available", lambda: False)
    monkeypatch.setattr(enc, "_keyring_available", lambda: False)

    shown = []
    monkeypatch.setattr(
        tab_general.feedback, "notify",
        lambda msg, level, **kw: shown.append((msg, level)),
    )
    monkeypatch.setattr(tab_general, "_KEYSTORE_WARNED", False)

    tab_general._warn_open_keystore_once()
    tab_general._warn_open_keystore_once()

    assert len(shown) == 1, f"предупреждений {len(shown)}, ожидался один"
    assert shown[0][1] is Level.WARNING
    assert "keystore" in shown[0][0].lower() or ".keystore" in shown[0][0]


def test_no_warning_when_key_is_sealed(manager, qapp, monkeypatch):
    import cashcontrol.core.security.encryption as enc
    from cashcontrol.gui.dialogs.settings import tab_general

    _mgr_cls, _keystore, monkeypatch = manager
    monkeypatch.setattr(enc, "dpapi_available", lambda: True)
    monkeypatch.setattr(enc, "_keyring_available", lambda: False)

    class _FakeCrypt:
        @staticmethod
        def CryptProtectData(data, *a, **kw):
            return b"sealed:" + data

        @staticmethod
        def CryptUnprotectData(blob, *a, **kw):
            return None, blob.removeprefix(b"sealed:")

    monkeypatch.setitem(__import__("sys").modules, "win32crypt", _FakeCrypt)

    shown = []
    monkeypatch.setattr(
        tab_general.feedback, "notify",
        lambda msg, level, **kw: shown.append((msg, level)),
    )
    monkeypatch.setattr(tab_general, "_KEYSTORE_WARNED", False)

    tab_general._warn_open_keystore_once()
    assert shown == []


def test_tab_general_calls_the_warning_on_load(manager, qapp, monkeypatch):
    from cashcontrol.gui.dialogs.settings.tab_general import TabGeneral
    from cashcontrol.infrastructure.config_manager import ConfigManager

    calls = []
    monkeypatch.setattr(
        "cashcontrol.gui.dialogs.settings.tab_general._warn_open_keystore_once",
        lambda *a, **kw: calls.append(1),
    )

    tab = TabGeneral()
    try:
        tab.load(ConfigManager())
        assert calls, "TabGeneral.load не предупреждает об открытом ключе"
    finally:
        tab.deleteLater()




