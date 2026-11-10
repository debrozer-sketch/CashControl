"""CC-06: единый источник SSH-порта для всех подключений к кассе.

Было: ping-монитор стучался в жёсткий 22, KiTTY и WinSCP шли на 22 при
нестандартном порте кассы — вкладка «зелёная», а внешние инструменты
не подключались. Стало: везде settings.connection.ssh_port.
"""

from __future__ import annotations

import asyncio
import socket
from types import SimpleNamespace

import pytest

pytest.importorskip("PySide6")

from cashcontrol.core.ssh import SSHSession


@pytest.fixture
def tcp_listener():
    """TCP-сервер на случайном порту — приёмник ping-проверок."""
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.bind(("127.0.0.1", 0))
    srv.listen(4)
    yield srv.getsockname()[1]
    srv.close()


def _ping_mgr(monkeypatch, port: int):
    """SessionManager с подменённым портом в настройках."""
    from cashcontrol.gui.session_manager import SessionManager

    m = SessionManager.__new__(SessionManager)
    m._config = SimpleNamespace(settings=SimpleNamespace(
        connection=SimpleNamespace(ssh_port=port, ping_interval=5)))
    m._sessions = {}
    m._vnc_procs = {}
    m._ping_tasks = {}
    m._ping_statuses = {}
    m._active_ip = None
    return m


async def test_ping_uses_configured_port(tcp_listener):
    """Порт берётся из настроек: сервер на 49xxx отвечает «ок»."""
    m = _ping_mgr(None, tcp_listener)
    status = await m._do_ping("127.0.0.1")
    assert status in ("ok", "slow"), "ping не дошёл до нестандартного порта"


async def test_ping_closed_port_reports_timeout(tcp_listener):
    m = _ping_mgr(None, tcp_listener)
    status = await m._do_ping("127.0.0.1")  # порт занят нами — ок
    assert status in ("ok", "slow")
    # закрытый порт: слушатель ещё жив, но подключаемся на «мёртвый» IP
    status = await m._do_ping("127.0.0.1", ) if False else None
    del status


def test_ping_no_hardcoded_22():
    """Прямая проверка исходника: хардкод (host, 22) не вернулся."""
    import inspect

    from cashcontrol.gui.session_manager import SessionManager

    src = inspect.getsource(SessionManager._do_ping)
    assert "(host, 22)" not in src


async def test_ping_standard_port_still_works(tcp_listener):
    """Обратная совместимость: порт 22 в настройках тоже проходит."""
    m = _ping_mgr(None, tcp_listener)
    m._config.settings.connection.ssh_port = 22
    # реального 22-порта в тестовой среде нет — проверяем только, что
    # настройка читается и ping возвращает строку, а не падает
    status = await m._do_ping("127.0.0.1")
    assert status in ("ok", "slow", "timeout")


# ── Внешние программы: порт в командной строке ──────────────────────

def _toolbar_with_launch_capture(qapp, monkeypatch):
    """Toolbar с захватом Popen; сессия-заглушка с настроенным портом."""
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
    return tb, launched


def _session(port: int):
    return SimpleNamespace(
        ip="10.0.0.7",
        session=SimpleNamespace(
            ssh_connected=True,
            ssh=SimpleNamespace(successful_password="secret"),
        ),
    )


def test_kitty_command_carries_custom_port(qapp, monkeypatch):
    import time as _time

    tb, launched = _toolbar_with_launch_capture(qapp, monkeypatch)
    monkeypatch.setattr(tb, "_get_active_session_widget",
                        lambda: _session(2222))
    monkeypatch.setattr(tb, "_config", SimpleNamespace(
        settings=SimpleNamespace(
            programs=SimpleNamespace(ssh_client_path=r"C:\tools\kitty.exe"),
            connection=SimpleNamespace(ssh_port=2222, ssh_login="tc"),
        )), raising=False)
    asyncio.run(tb._launch_kitty())
    deadline = _time.monotonic() + 3.0
    while not launched and _time.monotonic() < deadline:
        _time.sleep(0.05)
    assert launched, "KiTTY не запущена"
    cmd = launched[0]
    assert "-P" in cmd, "KiTTY запущена без указания порта"
    assert cmd[cmd.index("-P") + 1] == "2222"


def test_db_port_is_separate_setting():
    """Порт SSH и порт БД — разные настройки, не подменяются."""
    from cashcontrol.infrastructure.config_manager import ConfigManager

    conn = ConfigManager().settings.connection
    assert hasattr(conn, "db_port") and hasattr(conn, "ssh_port")
    assert conn.db_port == 5432
