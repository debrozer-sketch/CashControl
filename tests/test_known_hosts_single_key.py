"""Одна строка ключа на хост в known_hosts и права доступа к файлу.

Прежнее поведение дописывало вторую строку того же хоста при ротации
ключа. asyncssh принимает любое совпадение из известных строк, поэтому
старый ключ оставался доверенным и после ротации: подмена сервера по
старому ключу прошла бы незамеченной. Теперь при записи нового ключа
прежние записи того же хоста уходят.
"""

from __future__ import annotations

import sys

import pytest

from cashcontrol.core.ssh import SSHSession


class _FakeKey:
    def __init__(self, data: str) -> None:
        self._data = data

    def export_public_key(self, fmt: str = "openssh") -> bytes:
        return self._data.encode("ascii")


class _FakeConn:
    def __init__(self, key: _FakeKey) -> None:
        self._key = key

    def get_server_host_key(self):
        return self._key


@pytest.fixture
def session(tmp_path):
    """SSHSession с known_hosts во временном каталоге."""
    from cashcontrol.infrastructure import path_resolver

    kh = tmp_path / "known_hosts"
    monkeypatch = pytest.MonkeyPatch()
    monkeypatch.setattr(path_resolver, "get_known_hosts_file", lambda: kh, raising=False)
    s = SSHSession("10.0.0.1")
    s._known_hosts_entry = lambda: (kh, "[10.0.0.1]:22")
    yield s, kh
    monkeypatch.undo()


def _record(session, key_data: str) -> None:
    session._conn = _FakeConn(_FakeKey(key_data))
    session._record_host_key()
    session._conn = None


def test_rotated_key_replaces_the_old_one(session):
    """После ротации старый ключ перестаёт быть доверенным."""
    s, kh = session
    _record(s, "ssh-ed25519 AAAAGOOD")
    _record(s, "ssh-ed25519 AAAANEW")

    data = kh.read_text(encoding="utf-8")
    assert "AAAANEW" in data
    assert "AAAAGOOD" not in data, (
        f"старый ключ остался в known_hosts: {data!r}"
    )


def test_other_hosts_are_untouched_by_rotation(session):
    s, kh = session
    _record(s, "ssh-ed25519 AAAAHOST1")
    s._known_hosts_entry = lambda: (kh, "[10.0.0.2]:22")
    _record(s, "ssh-ed25519 AAAAHOST2")
    s._known_hosts_entry = lambda: (kh, "[10.0.0.1]:22")
    _record(s, "ssh-ed25519 AAAAHOST1B")

    data = kh.read_text(encoding="utf-8")
    assert "[10.0.0.2]:22 ssh-ed25519 AAAAHOST2" in data
    assert "[10.0.0.1]:22 ssh-ed25519 AAAAHOST1B" in data
    assert "AAAAHOST1 " not in data.replace("AAAAHOST1B", "")


def test_known_hosts_created_with_restrictive_perms(session):
    """На POSIX known_hosts не должен быть читаем всеми подряд."""
    s, kh = session
    _record(s, "ssh-ed25519 AAAANEWKEY")

    if sys.platform == "win32":
        pytest.skip("POSIX-права на Windows не работают")
    mode = kh.stat().st_mode & 0o777
    assert mode == 0o600, f"права known_hosts: {oct(mode)}"
