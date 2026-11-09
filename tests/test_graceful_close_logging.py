"""Штатное закрытие вкладки не должно сыпать ERROR-стеками в лог.

Вкладка закрыта посреди сбора: транспорт рвётся, летящие команды падают
с ChannelOpenError. Это следствие нашего действия — логируем INFO без
стека; ERROR остаётся только для реальных сбоев.
"""

from __future__ import annotations

import logging
from types import SimpleNamespace

import asyncssh
import pytest

from cashcontrol.core import ssh as ssh_mod
from cashcontrol.core.info.collectors._logging import log_collect_error

_OPEN_ERROR = (3, "SSH connection closed", "en-US")


class BoomError(RuntimeError):
    pass


def _make_session(*, closing: bool) -> ssh_mod.SSHSession:
    s = ssh_mod.SSHSession(host="1.2.3.4")
    s._closing = closing
    return s


@pytest.fixture
def caplog_info(caplog: pytest.LogCaptureFixture) -> pytest.LogCaptureFixture:
    caplog.set_level(logging.DEBUG)
    return caplog


def _raise_channel_open(*args, **kwargs):
    raise asyncssh.ChannelOpenError(*_OPEN_ERROR)


def _raise_boom(*args, **kwargs):
    raise BoomError("kaboom")


async def test_execute_drop_on_close_logs_info_not_error(
    caplog_info: pytest.LogCaptureFixture,
) -> None:
    s = _make_session(closing=True)
    conn = SimpleNamespace(is_closed=lambda: False, create_process=_raise_channel_open)
    s._conn = conn  # type: ignore[assignment]

    with pytest.raises(asyncssh.ChannelOpenError):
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
    # INFO-записи без traceback
    info_records = [r for r in caplog_info.records if r.levelno == logging.INFO]
    assert all(r.exc_info is None for r in info_records)


async def test_execute_real_failure_still_logs_error(
    caplog_info: pytest.LogCaptureFixture,
) -> None:
    s = _make_session(closing=False)
    conn = SimpleNamespace(is_closed=lambda: False, create_process=_raise_boom)
    s._conn = conn  # type: ignore[assignment]

    with pytest.raises(BoomError):
        await s.execute("cat /etc/os-release")

    assert any(
        r.levelno == logging.ERROR and "Command execution error" in r.message
        for r in caplog_info.records
    )


async def test_execute_not_closing_drop_is_error(
    caplog_info: pytest.LogCaptureFixture,
) -> None:
    """Дроп соединения без закрытия вкладки — настоящий сбой, ERROR."""
    s = _make_session(closing=False)
    conn = SimpleNamespace(is_closed=lambda: False, create_process=_raise_channel_open)
    s._conn = conn  # type: ignore[assignment]

    with pytest.raises(asyncssh.ChannelOpenError):
        await s.execute("cat /etc/os-release")

    assert any(
        r.levelno == logging.ERROR and "Command execution error" in r.message
        for r in caplog_info.records
    )


def test_is_connection_drop_classification() -> None:
    assert ssh_mod._is_connection_drop(asyncssh.ChannelOpenError(*_OPEN_ERROR))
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
