"""TOFU-зонд: ключ хоста узнаётся и подтверждается ДО отправки пароля.

Регрессия: первый контакт подключался с ``known_hosts=None`` и паролем —
asyncssh проходил аутентификацию к серверу с неподтверждённой личностью,
и секрет уходил в канал до диалога. Человек-посередине получал пароль,
даже когда пользователь затем отказывал ключу. Зонд проходит рукопожатие
без единого секрета: ``known_hosts`` — матчер без доверенных ключей,
ни пароля, ни ключей, ни агента.
"""

from __future__ import annotations

import asyncio

import asyncssh
import pytest

from cashcontrol.core import hostkey_confirm
from cashcontrol.core.ssh import SSHConnectionError, SSHSession


class _FakeConnectionSettings:
    def __init__(self) -> None:
        self.ssh_confirm_first_key = True
        self.ssh_port = 22
        self.ssh_login = "tc"
        self.timeout = 10.0


class _FakeConnection:
    def __init__(self) -> None:
        self.connection = _FakeConnectionSettings()


class _FakeConfig:
    def __init__(self) -> None:
        self.settings = _FakeConnection()


@pytest.fixture(autouse=True)
def _clean_handler():
    hostkey_confirm.set_handler(None)
    yield
    hostkey_confirm.set_handler(None)


@pytest.fixture
def session(tmp_path, monkeypatch):
    from cashcontrol.infrastructure import path_resolver

    kh = tmp_path / "known_hosts"
    monkeypatch.setattr(
        path_resolver, "get_known_hosts_file", lambda: kh, raising=False
    )
    s = SSHSession("10.0.0.1", config=_FakeConfig())
    s._known_hosts_entry = lambda: (kh, "[10.0.0.1]:22")
    return s, kh


def test_probe_sends_no_credentials(session, monkeypatch):
    """В подключении зонда нет пароля, ключей и агента."""
    s, _kh = session
    seen: list[dict] = []

    class _CaptureClient(asyncssh.SSHClient):
        def validate_host_public_key(self, host, addr, port, key):
            return True

    async def fake_connect(**kwargs):
        seen.append(kwargs)
        raise asyncssh.PermissionDenied("auth failed")

    monkeypatch.setattr(asyncssh, "connect", fake_connect)
    with pytest.raises(SSHConnectionError):
        asyncio.run(s._probe_host_key())

    assert len(seen) == 1
    kwargs = seen[0]
    assert "password" not in kwargs
    assert kwargs["client_keys"] == []
    assert kwargs["agent_path"] == ""
    # known_hosts не пустая строка: подстановка глобального ~/.ssh
    # вернула бы чужие доверенные ключи.
    assert callable(kwargs["known_hosts"])
    trusted, ca, revoked = kwargs["known_hosts"]("h", "a", 22)
    assert (trusted, ca, revoked) == ([], [], [])


def test_probe_result_confirmed_before_recording(session, monkeypatch):
    """Порядок первого контакта: зонд → подтверждение → запись. Пароля нет нигде."""
    s, _kh = session
    calls: list[str] = []

    async def handler(info):
        calls.append("confirm")
        return False  # пользователь отказывает ключу

    hostkey_confirm.set_handler(handler)

    key = asyncssh.generate_private_key("ssh-ed25519")

    async def fake_probe():
        calls.append("probe")
        return key

    def fake_record(key=None):
        calls.append("record")
        return True

    async def fake_dial(password, verify_host_key):
        calls.append(f"dial:{password}")
        raise AssertionError("пароль не должен уходить при отказе")

    monkeypatch.setattr(s, "_probe_host_key", fake_probe)
    monkeypatch.setattr(s, "_record_host_key", fake_record)
    monkeypatch.setattr(s, "_dial", fake_dial)
    monkeypatch.setattr(
        s, "_password_manager", type("PM", (), {
            "get_passwords_for_ip": lambda self, ip, kind: ["secret"],
            "cache_success": lambda self, *a: None,
        })()
    )

    with pytest.raises(SSHConnectionError):
        asyncio.run(s.connect())
    assert calls == ["probe", "confirm"], (
        f"порядок нарушен: {calls}; запись ключа и пароль не должны "
        "выполняться до подтверждения"
    )


def test_recording_failure_blocks_connection(session, monkeypatch):
    """Ключ не записан (файл занят) — соединение не продолжается."""
    s, _kh = session
    key = asyncssh.generate_private_key("ssh-ed25519")

    async def handler(info):
        return True

    hostkey_confirm.set_handler(handler)

    async def fake_probe():
        return key

    async def fake_dial(password, verify):
        raise AssertionError("dial не должен вызываться после неудачной записи")

    monkeypatch.setattr(s, "_probe_host_key", fake_probe)
    monkeypatch.setattr(s, "_record_host_key", lambda key=None: False)
    monkeypatch.setattr(s, "_dial", fake_dial)
    monkeypatch.setattr(
        s, "_password_manager", type("PM", (), {
            "get_passwords_for_ip": lambda self, ip, kind: ["secret"],
            "cache_success": lambda self, *a: None,
        })()
    )

    with pytest.raises(SSHConnectionError, match="known_hosts"):
        asyncio.run(s.connect())
