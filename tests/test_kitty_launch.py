"""KiTTY: запуск без молчаливого доверия новому host key.

Было: -auto-store-sshkey автоматически сохранял ЛЮБОЙ новый ключ при
первом контакте — пользователь не подтверждал доверие, TOFU на Windows-
ветке обходился. Стало: флаг удалён; KiTTY показывает штатный запрос на
новый ключ, прежний ключ из своего реестра используется без вопроса,
изменившийся ключ приводит к предупреждению/отказу (mismatch КiTTY
детектирует независимо от флага).
"""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

pytest.importorskip("PySide6")

from cashcontrol.core.ssh import SSHSession


def _toolbar_with_launch_capture(qapp, monkeypatch):
    from cashcontrol.gui.toolbar import CashToolbar

    class _NoMgr:
        pass

    monkeypatch.setattr(
        "cashcontrol.infrastructure.config_manager._IS_LINUX", False,
        raising=False)
    monkeypatch.setattr(
        "cashcontrol.builtin.ssh_terminal_launcher.should_use_builtin_ssh",
        lambda path: False,
    )
    monkeypatch.setattr(SSHSession, "is_host_trusted", classmethod(
        lambda cls, host, port: True))
    launched = []
    monkeypatch.setattr("cashcontrol.gui.toolbar.subprocess.Popen",
                        lambda cmd, **kw: launched.append(cmd))
    monkeypatch.setattr(
        "cashcontrol.gui.toolbar.feedback.notify",
        lambda msg, level, **kw: None,
    )
    tb = CashToolbar(_NoMgr())
    monkeypatch.setattr(tb, "_get_active_session_widget",
                        lambda: SimpleNamespace(
                            ip="10.0.0.7",
                            session=SimpleNamespace(
                                ssh_connected=True,
                                ssh=SimpleNamespace(
                                    successful_password="secret"),
                            )), raising=False)
    monkeypatch.setattr(tb, "_config", SimpleNamespace(
        settings=SimpleNamespace(
            programs=SimpleNamespace(ssh_client_path=r"C:\tools\kitty.exe"),
            connection=SimpleNamespace(ssh_port=2222, ssh_login="tc"),
        )), raising=False)
    return tb, launched


def _wait_launched(launched, seconds: float = 3.0) -> bool:
    import time as _time

    deadline = _time.monotonic() + seconds
    while not launched and _time.monotonic() < deadline:
        _time.sleep(0.05)
    return bool(launched)


def test_kitty_does_not_auto_store_host_key(qapp, monkeypatch):
    """-auto-store-sshkey отсутствует: новый ключ подтверждает человек."""
    tb, launched = _toolbar_with_launch_capture(qapp, monkeypatch)
    asyncio.run(tb._launch_kitty())
    assert _wait_launched(launched), "KiTTY не запущена"
    cmd = launched[0]
    assert "-auto-store-sshkey" not in cmd, (
        "молчаливое доверие новому ключу вернулось в запуск KiTTY")


def test_kitty_command_preserves_connection_params(qapp, monkeypatch):
    """Удаление флага не задело остальное: user@host, -P порт, -pw."""
    tb, launched = _toolbar_with_launch_capture(qapp, monkeypatch)
    asyncio.run(tb._launch_kitty())
    assert _wait_launched(launched)
    cmd = launched[0]
    assert cmd[0] == r"C:\tools\kitty.exe"
    assert "tc@10.0.0.7" in cmd
    assert cmd[cmd.index("-P") + 1] == "2222"
    assert "-pw" in cmd and cmd[cmd.index("-pw") + 1] == "secret"


def test_kitty_password_not_in_logs(qapp, monkeypatch):
    """Пароль не попадает в журнал запуска."""
    tb, launched = _toolbar_with_launch_capture(qapp, monkeypatch)
    records: list[str] = []

    class _Capture:
        def info(self, msg, *a, **kw):
            records.append(str(msg) % a if a else str(msg))

        def warning(self, msg, *a, **kw):
            records.append(str(msg) % a if a else str(msg))

        def error(self, msg, *a, **kw):
            records.append(str(msg) % a if a else str(msg))

    import cashcontrol.gui.toolbar as tb_mod

    monkeypatch.setattr(tb_mod, "logger", _Capture())
    asyncio.run(tb._launch_kitty())
    assert _wait_launched(launched)
    assert not any("secret" in r for r in records), (
        "пароль попал в журнал запуска KiTTY")


def test_kitty_without_password_has_no_pw_flag(qapp, monkeypatch):
    """Без пароля -pw не подставляется с пустым значением."""
    tb, launched = _toolbar_with_launch_capture(qapp, monkeypatch)
    # сессия без успешного пароля: _launch_kitty берёт его только из
    # session.ssh.successful_password
    monkeypatch.setattr(tb, "_get_active_session_widget",
                        lambda: SimpleNamespace(
                            ip="10.0.0.7",
                            session=SimpleNamespace(
                                ssh_connected=False,
                                ssh=SimpleNamespace(
                                    successful_password=None),
                            )), raising=False)
    asyncio.run(tb._launch_kitty())
    assert _wait_launched(launched)
    cmd = launched[0]
    assert "-pw" not in cmd
    assert "-auto-store-sshkey" not in cmd
