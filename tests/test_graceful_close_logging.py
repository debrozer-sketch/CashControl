"""Штатное закрытие соединения не сыплет ERROR-стеками в лог.

Кусок 3а: дроп приходит из моста (RuntimeError «disconnected») —
при закрытой вкладке это INFO-строка без стека; ERROR остаётся для
реальных сбоев. Аудит ошибок сборки (log_collect_error) не менялся.
"""

from __future__ import annotations

import logging
from types import SimpleNamespace

import pytest
from tests._ssh_fakes import install

from cashcontrol.core import ssh as ssh_mod
from cashcontrol.core.info.collectors._logging import log_collect_error


@pytest.fixture
def caplog_info(caplog: pytest.LogCaptureFixture) -> pytest.LogCaptureFixture:
    caplog.set_level(logging.DEBUG)
    return caplog


async def test_execute_drop_on_close_logs_info_not_error(
    caplog_info: pytest.LogCaptureFixture, monkeypatch
) -> None:
    bridge = install(monkeypatch, ssh_mod)
    s = ssh_mod.SSHSession(host="1.2.3.4")
    s._closing = True
    bridge.connected = True
    bridge.execute_error = "disconnected: соединение разорвано"

    with pytest.raises(ssh_mod.SSHConnectionError):
        await s.execute("cat /etc/os-release")

    messages = [(r.levelno, r.message) for r in caplog_info.records]
    assert any(
        lvl == logging.INFO and "Command cancelled: closing" in msg
        for lvl, msg in messages
    ), messages
    assert not any(
        lvl == logging.ERROR and "Command execution error" in msg
        for lvl, msg in messages
    ), messages
    # INFO-строки без traceback
    info_records = [r for r in caplog_info.records if r.levelno == logging.INFO]
    assert all(r.exc_info is None for r in info_records)


async def test_execute_real_failure_still_logs_error(
    caplog_info: pytest.LogCaptureFixture, monkeypatch
) -> None:
    bridge = install(monkeypatch, ssh_mod)
    s = ssh_mod.SSHSession(host="1.2.3.4")
    bridge.connected = True
    bridge.execute_error = "transport: kaboom"

    with pytest.raises(ssh_mod.SSHConnectionError):
        await s.execute("cat /etc/os-release")

    assert any(
        r.levelno == logging.ERROR and "Command execution error" in r.message
        for r in caplog_info.records
    )


async def test_execute_not_closing_drop_is_error(
    caplog_info: pytest.LogCaptureFixture, monkeypatch
) -> None:
    """Дроп соединения вне закрытия вкладки — полноценный сбой, ERROR."""
    bridge = install(monkeypatch, ssh_mod)
    s = ssh_mod.SSHSession(host="1.2.3.4")
    bridge.connected = True
    bridge.execute_error = "disconnected: сеть умерла"

    with pytest.raises(ssh_mod.SSHConnectionError):
        await s.execute("cat /etc/os-release")

    assert any(
        r.levelno == logging.ERROR and "Command execution error" in r.message
        for r in caplog_info.records
    )


def test_is_connection_drop_classification() -> None:
    # Классификатор остаётся для сборщиков: типы asyncssh и OSError.
    import asyncssh

    assert ssh_mod._is_connection_drop(asyncssh.ChannelOpenError(3, "closed", "en-US"))
    assert ssh_mod._is_connection_drop(asyncssh.ConnectionLost("x"))
    assert ssh_mod._is_connection_drop(ssh_mod.SSHConnectionError("no conn"))
    assert ssh_mod._is_connection_drop(OSError("network down"))
    assert not ssh_mod._is_connection_drop(RuntimeError("bug"))


def test_log_collect_error_closing_is_info(caplog_info: pytest.LogCaptureFixture) -> None:
    session = SimpleNamespace(host="1.2.3.4", ssh=SimpleNamespace(is_closing=True))
    log_collect_error(session, "cash type detection", RuntimeError("x"))  # type: ignore[arg-type]
    assert any(
        r.levelno == logging.INFO and "Collect cancelled: closing" in r.message
        for r in caplog_info.records
    )
    assert not any(r.levelno == logging.ERROR for r in caplog_info.records)


def test_log_collect_error_alive_is_error(caplog_info: pytest.LogCaptureFixture) -> None:
    session = SimpleNamespace(host="1.2.3.4", ssh=SimpleNamespace(is_closing=False))
    log_collect_error(session, "cash type detection", RuntimeError("boom"))  # type: ignore[arg-type]
    assert any(
        r.levelno == logging.ERROR and "boom" in r.message
        for r in caplog_info.records
    )
