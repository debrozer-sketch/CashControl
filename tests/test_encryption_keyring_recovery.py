"""CC-01: потеря мастер-ключа при отказе keyring.

Было: _keyring_set глотал исключение backend'а, а _write_key_bytes после
этого удалял data/.keystore — единственную копию ключа. Теперь запись в
keyring подтверждается чтением назад, файл удаляется только после
проверенной записи, при сбое ключ падает в файловое хранилище.
"""

from __future__ import annotations

import sys

import pytest

from cashcontrol.core.security import encryption


class _FakeKeyring:
    """Заменитель модуля keyring с управляемыми отказами."""

    def __init__(self) -> None:
        self.store: dict[str, str] = {}
        self.fail_set = False
        self.lose_after_set = False

    def set_password(self, service: str, key: str, value: str) -> None:
        if self.fail_set:
            raise RuntimeError("Secret Service is down")
        self.store[key] = value

    def get_password(self, service: str, key: str) -> str | None:
        if self.lose_after_set:
            return None
        return self.store.get(key)


@pytest.fixture
def env(tmp_path, monkeypatch):
    """EncryptionManager на временном keystore + подменный keyring."""
    from cashcontrol.infrastructure import path_resolver

    keystore = tmp_path / ".keystore"
    monkeypatch.setattr(
        path_resolver, "get_keystore_file", lambda: keystore, raising=False
    )
    monkeypatch.setattr(
        encryption, "get_keystore_file", lambda: keystore, raising=False
    )
    fake = _FakeKeyring()
    monkeypatch.setattr(encryption, "dpapi_available", lambda: False)
    monkeypatch.setattr(encryption, "_keyring_available", lambda: True)
    monkeypatch.setitem(sys.modules, "keyring", fake)
    encryption.EncryptionManager._reset_singleton()
    yield keystore, fake
    encryption.EncryptionManager._reset_singleton()


def _fresh_manager():
    return encryption.EncryptionManager()


def test_keyring_success_keeps_only_keyring(env):
    keystore, _fake = env
    mgr = _fresh_manager()
    token = mgr.encrypt("secret")
    assert not keystore.exists(), ".keystore должен уйти после проверенной записи"
    assert mgr.key_is_open is False
    assert mgr.decrypt(token) == "secret"


def test_keyring_backend_down_falls_back_to_file(env):
    """Backend установлен, но запись падает: ключ обязан остаться в файле."""
    keystore, fake = env
    fake.fail_set = True
    mgr = _fresh_manager()
    token = mgr.encrypt("secret")
    assert keystore.exists(), "при сбое keyring файловая копия обязательна"
    assert mgr.key_is_open is True
    assert mgr.decrypt(token) == "secret"


def test_keyring_silently_loses_key_falls_back_to_file(env):
    """set() прошёл, get() возвращает None — записью это не считается."""
    keystore, fake = env
    fake.lose_after_set = True
    mgr = _fresh_manager()
    token = mgr.encrypt("secret")
    assert keystore.exists(), "неподтверждённая запись не даёт права удалять файл"
    assert mgr.decrypt(token) == "secret"


def test_legacy_migration_failure_keeps_working_key(env):
    """Миграция legacy-ключа при мёртвом keyring не теряет ключ."""
    keystore, fake = env
    from cryptography.fernet import Fernet

    key = Fernet.generate_key()
    keystore.write_bytes(key)
    fake.fail_set = True

    mgr = _fresh_manager()
    token = mgr.encrypt("secret")
    assert mgr.decrypt(token) == "secret"
    # Ключ в файле валиден и переживает перезапуск
    encryption.EncryptionManager._reset_singleton()
    mgr2 = _fresh_manager()
    assert mgr2.decrypt(token) == "secret"


def test_legacy_migration_success_removes_plaintext(env):
    keystore, _fake = env
    from cryptography.fernet import Fernet

    key = Fernet.generate_key()
    keystore.write_bytes(key)

    mgr = _fresh_manager()
    assert not keystore.exists()
    assert mgr.key_is_open is False

    # Перезапуск: ключ читается из keyring и совпадает
    encryption.EncryptionManager._reset_singleton()
    mgr2 = _fresh_manager()
    token = mgr2.encrypt("secret")
    assert mgr.decrypt(token) == mgr2.decrypt(token)


def test_no_keyring_at_all_stays_in_file(env, monkeypatch):
    keystore, _fake = env
    monkeypatch.setattr(encryption, "_keyring_available", lambda: False)
    mgr = _fresh_manager()
    token = mgr.encrypt("secret")
    assert keystore.exists()
    assert mgr.key_is_open is True
    assert mgr.decrypt(token) == "secret"
