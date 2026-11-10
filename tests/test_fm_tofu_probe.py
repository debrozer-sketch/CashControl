"""TOFU-зонд файлового менеджера: пароль не уходит до подтверждения ключа."""

from __future__ import annotations

import asyncio

import asyncssh
import pytest

from cashcontrol.builtin.file_manager import ssh_connect
from cashcontrol.builtin.file_manager.ssh_connect import connect_with_tofu


def test_probe_sends_no_credentials(monkeypatch, tmp_path):
    seen: list[dict] = []

    async def fake_connect(**kwargs):
        seen.append(kwargs)
        raise asyncssh.PermissionDenied("auth failed")

    monkeypatch.setattr(asyncssh, "connect", fake_connect)

    from cashcontrol.builtin.file_manager.models import HostKeyMismatchError

    with pytest.raises(HostKeyMismatchError):
        asyncio.run(
            ssh_connect._probe_host_key(
                host="10.0.0.1", port=22, username="tc", timeout=5.0
            )
        )

    assert len(seen) == 1
    kwargs = seen[0]
    assert "password" not in kwargs
    assert kwargs["client_keys"] == []
    assert kwargs["agent_path"] == ""
    assert callable(kwargs["known_hosts"])


def test_setting_off_auto_trusts_key(monkeypatch, tmp_path):
    """ssh_confirm_first_key=False: ключ записывается без диалога."""
    key = asyncssh.generate_private_key("ssh-ed25519")
    calls: list[str] = []

    def _fail_handler(*a, **kw):
        calls.append("dialog")
        return False

    class _Store:
        path = tmp_path / "known_hosts"

        def is_known(self, host, port):
            return False

        def record(self, host, port, key_bytes):
            calls.append("record")
            return True

    async def fake_probe(**kwargs):
        calls.append("probe")
        return key

    async def fake_connect(**kwargs):
        raise asyncssh.PermissionDenied("ожидаемо")

    monkeypatch.setattr(ssh_connect, "_probe_host_key", fake_probe)
    import cashcontrol.core.hostkey_confirm as _hc

    monkeypatch.setattr(
        _hc, "get_handler", staticmethod(lambda: _fail_handler), raising=False
    )
    monkeypatch.setattr(asyncssh, "connect", fake_connect)
    monkeypatch.setattr(
        ssh_connect, "migrate_legacy_known_hosts", lambda path: None
    )

    from cashcontrol.builtin.file_manager.models import RemoteAuthError

    with pytest.raises(RemoteAuthError):
        asyncio.run(
            connect_with_tofu(
                host="10.0.0.1",
                username="tc",
                password="secret",
                hostkey_store=_Store(),
                confirm_first_key=False,
            )
        )

    # Диалог не открывался, ключ записан
    assert calls == ["probe", "record"], calls


def test_first_contact_records_key_without_password(monkeypatch, tmp_path):
    """Первый контакт: зонд → подтверждение → запись → dial с паролем."""
    calls: list[str] = []
    key = asyncssh.generate_private_key("ssh-ed25519")

    async def fake_probe(**kwargs):
        calls.append("probe")
        return key

    async def fake_confirm(server_key, host, port, handler, confirm=None):
        calls.append("confirm")
        return True

    monkeypatch.setattr(ssh_connect, "_probe_host_key", fake_probe)
    monkeypatch.setattr(ssh_connect, "_confirm_first_key", fake_confirm)

    class _Store:
        path = tmp_path / "known_hosts"

        def is_known(self, host, port):
            return False

        def record(self, host, port, key_bytes):
            calls.append("record")
            return True

    monkeypatch.setattr(
        ssh_connect, "HostKeyStore", lambda path: _Store(), raising=False
    )
    monkeypatch.setattr(
        ssh_connect, "migrate_legacy_known_hosts", lambda path: None
    )

    async def fake_connect(**kwargs):
        calls.append(f"dial:{'password' if 'password' in kwargs else 'no-password'}")
        assert kwargs["known_hosts"] == str(store.path)
        raise asyncssh.PermissionDenied("неверный пароль (ожидаемо в тесте)")

    store = _Store()
    monkeypatch.setattr(asyncssh, "connect", fake_connect)

    from cashcontrol.builtin.file_manager.models import RemoteAuthError

    with pytest.raises(RemoteAuthError):
        asyncio.run(
            connect_with_tofu(
                host="10.0.0.1",
                username="tc",
                password="secret",
                hostkey_store=store,
            )
        )

    assert calls == ["probe", "confirm", "record", "dial:password"], calls
