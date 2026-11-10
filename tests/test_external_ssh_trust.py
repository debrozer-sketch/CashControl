"""CC-02: внешний SSH-клиент не должен обходить TOFU-проверку.

Было: ssh -o StrictHostKeyChecking=no — подключение к любому серверу
без проверки ключа, пароль уходил кому угодно. Стало: внешний клиент
разделяет data/known_hosts встроенного SSH; неподтверждённая касса —
отказ с уведомлением, пароль не передаётся.
"""

from __future__ import annotations

from types import SimpleNamespace

import pytest

pytest.importorskip("PySide6")

from cashcontrol.core.ssh import SSHSession


@pytest.fixture
def kh_file(tmp_path, monkeypatch):
    """known_hosts во временном каталоге."""
    kh = tmp_path / "known_hosts"
    monkeypatch.setattr(SSHSession, "known_hosts_file", staticmethod(lambda: kh))
    return kh


def test_trusted_host_with_default_port(kh_file):
    kh_file.write_text("10.0.0.7 ssh-ed25519 AAAAfake\n", encoding="utf-8")
    assert SSHSession.is_host_trusted("10.0.0.7", 22) is True


def test_trusted_host_with_custom_port_uses_bracket_format(kh_file):
    """Формат записи для нестандартного порта — [host]:port, как в OpenSSH."""
    kh_file.write_text("[10.0.0.7]:2222 ssh-ed25519 AAAAfake\n", encoding="utf-8")
    assert SSHSession.is_host_trusted("10.0.0.7", 2222) is True
    # Порт 22 не должен совпасть с записью [host]:2222
    assert SSHSession.is_host_trusted("10.0.0.7", 22) is False


def test_unknown_host_is_not_trusted(kh_file):
    kh_file.write_text("10.0.0.7 ssh-ed25519 AAAAfake\n", encoding="utf-8")
    assert SSHSession.is_host_trusted("10.0.0.9", 22) is False


def test_missing_known_hosts_file_is_not_trusted(kh_file):
    assert not kh_file.exists()
    assert SSHSession.is_host_trusted("10.0.0.7", 22) is False


def _toolbar(qapp, monkeypatch, trusted: bool):
    """CashToolbar с подменённой проверкой доверия и захватом notify/Popen."""
    from cashcontrol.gui.toolbar import CashToolbar

    class _NoMgr:
        pass

    monkeypatch.setattr(
        "cashcontrol.infrastructure.config_manager._IS_LINUX", True,
        raising=False)
    monkeypatch.setattr(
        "cashcontrol.builtin.ssh_terminal_launcher.should_use_builtin_ssh",
        lambda path: False,
    )
    monkeypatch.setattr(SSHSession, "is_host_trusted", classmethod(
        lambda cls, host, port: trusted))
    launched = []
    monkeypatch.setattr("cashcontrol.gui.toolbar.subprocess.Popen",
                        lambda cmd, **kw: launched.append(cmd))
    notified = []
    monkeypatch.setattr(
        "cashcontrol.gui.toolbar.feedback.notify",
        lambda msg, level, **kw: notified.append((msg, level)),
    )
    tb = CashToolbar(_NoMgr())
    return tb, launched, notified


def _fake_session():
    return SimpleNamespace(
        ip="10.0.0.7",
        session=SimpleNamespace(ssh_connected=False, ssh=SimpleNamespace(
            successful_password=None)),
    )


def test_external_ssh_refuses_untrusted_host(qapp, monkeypatch):
    tb, launched, notified = _toolbar(qapp, monkeypatch, trusted=False)
    monkeypatch.setattr(tb, "_get_active_session_widget", lambda: _fake_session())
    asyncio_run(tb._launch_kitty())
    assert launched == [], "пароль нельзя передавать неподтверждённому серверу"
    assert notified, "об отказе нужно сообщить пользователю"


def test_external_ssh_launches_for_trusted_host(qapp, monkeypatch):
    import time as _time

    tb, launched, notified = _toolbar(qapp, monkeypatch, trusted=True)
    monkeypatch.setattr(tb, "_get_active_session_widget", lambda: _fake_session())
    asyncio_run(tb._launch_kitty())
    # Запуск идёт в фоновом потоке с задержкой 0.2с — ждём появления
    deadline = _time.monotonic() + 3.0
    while not launched and _time.monotonic() < deadline:
        _time.sleep(0.05)
    assert len(launched) == 1
    cmd = launched[0]
    assert "StrictHostKeyChecking=no" not in cmd, (
        "отключение проверки host key недопустимо")
    assert "StrictHostKeyChecking=yes" in cmd
    assert "UserKnownHostsFile" in " ".join(cmd)
    assert "-p" in cmd, "нестандартный порт обязан передаваться"
    assert notified == []


def asyncio_run(coro):
    import asyncio
    return asyncio.run(coro)
