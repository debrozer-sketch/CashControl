"""Жизненный цикл каналов: оркестрация Python, таймауты scp.

Кусок 3а: terminate по таймауту, сериализация connect и лимит каналов
живут в ядре cc-ssh (Rust-тесты). Здесь остаются:
- перевод command_timeout моста в TimeoutError;
- отказ execute при неактивном мосте;
- сторожа передач (stall/deadline/прогресс) — unchanged, asyncssh.
"""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest
from tests._ssh_fakes import install

from cashcontrol.core import ssh as ssh_mod
from cashcontrol.core.ssh import SSHConnectionError, SSHSession


async def test_execute_timeout_maps_to_timeouterror(monkeypatch) -> None:
    """command_timeout моста — asyncio.TimeoutError, как у _3."""
    bridge = install(monkeypatch, ssh_mod)
    s = SSHSession(host="10.0.0.5")
    bridge.connected = True
    bridge.execute_error = "command_timeout: Таймаут выполнения команды"

    with pytest.raises(TimeoutError):
        await s.execute("sleep 999", timeout=5)
    assert bridge.execute_calls == [("sleep 999", 5)]


async def test_execute_cancel_propagates(monkeypatch) -> None:
    """Внешняя отмена задачи не глотается (поток to_thread дочистится сам)."""
    import threading
    import time as _time

    bridge = install(monkeypatch, ssh_mod)
    s = SSHSession(host="10.0.0.5")
    bridge.connected = True
    started = threading.Event()

    def _blocking_execute(command, timeout_s=None):
        started.set()
        _time.sleep(30)
        return {"exit_code": 0, "success": True, "stdout": "", "stderr": ""}

    bridge.execute = _blocking_execute  # type: ignore[method-assign]

    task = asyncio.ensure_future(s.execute("sleep 999", timeout=3600))
    await asyncio.to_thread(started.wait, 5)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task


async def test_execute_after_disconnect_raises(monkeypatch) -> None:
    """execute после disconnect — SSHConnectionError без похода в мост."""
    bridge = install(monkeypatch, ssh_mod)
    s = SSHSession(host="10.0.0.5")
    bridge.connected = True
    await s.disconnect()
    bridge.connected = False

    with pytest.raises(SSHConnectionError):
        await s.execute("uptime")
    assert bridge.execute_calls == []


async def test_disconnect_closes_transfer_conn_and_bridge(monkeypatch) -> None:
    bridge = install(monkeypatch, ssh_mod)
    s = SSHSession(host="10.0.0.5")
    bridge.connected = True
    closed: list[bool] = []

    async def _wait_closed():
        return None

    s._conn = SimpleNamespace(
        is_closed=lambda: False, close=lambda: closed.append(True),
        wait_closed=_wait_closed, abort=lambda: closed.append(True),
    )

    await s.disconnect()

    assert closed == [True]
    assert bridge.disconnected_count == 1
    assert s.is_connected is False


async def test_abort_is_sync_and_hard(monkeypatch) -> None:
    """abort из GUI (sync): рвёт транспорт без ожидания, ставит closing."""
    bridge = install(monkeypatch, ssh_mod)
    s = SSHSession(host="10.0.0.5")
    bridge.connected = True
    s._conn = SimpleNamespace(is_closed=lambda: False, abort=lambda: None)

    s.abort()

    assert bridge.aborted is True
    assert s.is_closing is True
    assert s._conn is None


def _transfer_session() -> tuple[SSHSession, dict]:
    """SSHSession для передач: пароль есть, conn подменяется тестом."""
    sess = SSHSession.__new__(SSHSession)
    sess.host = "10.0.0.5"
    sess.port = 22
    sess.login = "tc"
    sess.timeout = 5.0
    sess._conn = None
    sess._successful_password = "pass"
    sess._closing = False
    sess._loop = None
    sess._bridge = None
    counters: dict = {"dial": 0}
    return sess, counters


# --- Сторожа передач (unchanged, asyncssh + _guarded_transfer) ---

@pytest.mark.asyncio
async def test_transfer_stall_timeout_kills_silent_transfer(monkeypatch, tmp_path):
    from cashcontrol.core.ssh import TRANSFER_STALL_TIMEOUT

    sess, _ = _transfer_session()
    sess._conn = SimpleNamespace(is_closed=lambda: False)

    async def _silent_scp(*args, **kwargs):
        await asyncio.sleep(3600)

    monkeypatch.setattr("asyncssh.scp", _silent_scp)
    monkeypatch.setattr("cashcontrol.core.ssh.TRANSFER_POLL_INTERVAL", 0.05)

    with pytest.raises(TimeoutError, match="stalled"):
        await sess.upload_file(
            str(tmp_path / "local.bin"), "/tmp/remote.bin",
            timeout=None, stall_timeout=0.2,
        )
    assert TRANSFER_STALL_TIMEOUT == 60.0


@pytest.mark.asyncio
async def test_transfer_with_progress_is_not_stalled(monkeypatch, tmp_path):
    sess, _ = _transfer_session()
    sess._conn = SimpleNamespace(is_closed=lambda: False)
    progress_seen: list[int] = []

    async def _slow_scp(*args, **kwargs):
        handler = kwargs["progress_handler"]
        for step in range(6):
            await asyncio.sleep(0.08)
            handler("src", "dst", (step + 1) * 100, 600)
        return None

    monkeypatch.setattr("asyncssh.scp", _slow_scp)
    monkeypatch.setattr("cashcontrol.core.ssh.TRANSFER_POLL_INTERVAL", 0.02)

    await sess.download_file(
        "/tmp/remote.bin", str(tmp_path / "local.bin"),
        timeout=None, stall_timeout=1.0,
        progress_handler=lambda s, d, c, t: progress_seen.append(c),
    )
    assert progress_seen[-1] == 600


@pytest.mark.asyncio
async def test_transfer_cancel_closes_transfer_task(monkeypatch, tmp_path):
    sess, _ = _transfer_session()
    sess._conn = SimpleNamespace(is_closed=lambda: False)

    async def _hung_scp(*args, **kwargs):
        await asyncio.sleep(3600)

    monkeypatch.setattr("asyncssh.scp", _hung_scp)
    monkeypatch.setattr("cashcontrol.core.ssh.TRANSFER_POLL_INTERVAL", 0.02)

    task = asyncio.ensure_future(
        sess.upload_file(
            str(tmp_path / "local.bin"), "/tmp/remote.bin",
            timeout=None, stall_timeout=None,
        )
    )
    await asyncio.sleep(0.1)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task


@pytest.mark.asyncio
async def test_total_timeout_bounds_live_transfer(monkeypatch, tmp_path):
    sess, _ = _transfer_session()
    sess._conn = SimpleNamespace(is_closed=lambda: False)

    async def _endless_progress_scp(*args, **kwargs):
        handler = kwargs["progress_handler"]
        for step in range(1000):  # прогресс идёт — stall не сработает
            await asyncio.sleep(0.02)
            handler("src", "dst", step, 1_000_000)
        return None

    monkeypatch.setattr("asyncssh.scp", _endless_progress_scp)
    monkeypatch.setattr("cashcontrol.core.ssh.TRANSFER_POLL_INTERVAL", 0.02)

    with pytest.raises(TimeoutError, match="exceeded"):
        await sess.download_file(
            "/tmp/remote.bin", str(tmp_path / "local.bin"),
            timeout=0.5, stall_timeout=None,
        )


@pytest.mark.asyncio
async def test_progress_handler_still_called_for_caller(monkeypatch, tmp_path):
    sess, _ = _transfer_session()
    sess._conn = SimpleNamespace(is_closed=lambda: False)
    caller_progress: list[tuple] = []

    async def _scp_once(*args, **kwargs):
        kwargs["progress_handler"]("src", "dst", 100, 100)
        return None

    monkeypatch.setattr("asyncssh.scp", _scp_once)

    await sess.download_file(
        "/tmp/remote.bin", str(tmp_path / "local.bin"),
        timeout=5, progress_handler=lambda s, d, c, t: caller_progress.append((c, t)),
    )
    assert caller_progress == [(100, 100)]
