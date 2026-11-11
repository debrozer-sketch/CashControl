"""Жизненный цикл каналов: оркестрация Python, таймауты передач.

Кусок 3а: terminate по таймауту, сериализация connect и лимит каналов
живут в ядре cc-ssh (Rust-тесты). Кусок 8: передачи — kernel SCP,
сторож шага протокола тоже в ядре (STEP_TIMEOUT). Здесь остаются:
- перевод command_timeout моста в TimeoutError;
- отказ execute при неактивном мосте;
- общий дедлайн и отмена передачи (_kernel_scp).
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


async def test_disconnect_closes_bridge(monkeypatch) -> None:
    bridge = install(monkeypatch, ssh_mod)
    s = SSHSession(host="10.0.0.5")
    bridge.connected = True

    await s.disconnect()

    assert bridge.disconnected_count == 1
    assert s.is_connected is False


async def test_abort_is_sync_and_hard(monkeypatch) -> None:
    """abort из GUI (sync): рвёт транспорт без ожидания, ставит closing."""
    bridge = install(monkeypatch, ssh_mod)
    s = SSHSession(host="10.0.0.5")
    bridge.connected = True

    s.abort()

    assert bridge.aborted is True
    assert s.is_closing is True


def _transfer_session() -> tuple[SSHSession, dict]:
    """SSHSession для передач: мост подменяется тестом."""
    sess = SSHSession.__new__(SSHSession)
    sess.host = "10.0.0.5"
    sess.port = 22
    sess.login = "tc"
    sess.timeout = 5.0
    sess._successful_password = "pass"
    sess._closing = False
    sess._loop = None
    counters: dict = {"calls": []}
    sess._bridge = SimpleNamespace(
        is_connected=lambda: True,
        scp_upload=lambda *a, **kw: counters["calls"].append(("upload", *a)),
        scp_download=lambda *a, **kw: counters["calls"].append(("download", *a)),
    )
    return sess, counters


# --- Передачи (kernel SCP, кусочек 8) ---

@pytest.mark.asyncio
async def test_upload_goes_to_kernel_scp(tmp_path):
    sess, counters = _transfer_session()
    local = tmp_path / "local.bin"
    local.write_bytes(b"data")

    await sess.upload_file(str(local), "/tmp/remote.bin", preserve=False)

    assert counters["calls"] == [("upload", str(local), "/tmp/remote.bin", False)]


@pytest.mark.asyncio
async def test_download_without_sftp_goes_to_kernel_scp(monkeypatch, tmp_path):
    sess, counters = _transfer_session()
    monkeypatch.setattr(
        SSHSession, "_try_kernel_sftp", lambda self: asyncio.sleep(0, result=None)
    )

    await sess.download_file("/tmp/remote.bin", str(tmp_path / "local.bin"))

    assert counters["calls"] == [("download", "/tmp/remote.bin", str(tmp_path / "local.bin"), True)]


@pytest.mark.asyncio
async def test_transfer_cancel_closes_transfer_task(tmp_path):
    sess, _ = _transfer_session()

    def _hung_upload(*args, **kwargs):
        import time as _time

        _time.sleep(3600)

    sess._bridge = SimpleNamespace(
        is_connected=lambda: True, scp_upload=_hung_upload
    )

    task = asyncio.ensure_future(
        sess.upload_file(str(tmp_path / "local.bin"), "/tmp/remote.bin")
    )
    await asyncio.sleep(0.1)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task


@pytest.mark.asyncio
async def test_total_timeout_bounds_live_transfer(monkeypatch, tmp_path):
    sess, _ = _transfer_session()

    def _endless_upload(*args, **kwargs):
        import time as _time

        _time.sleep(3600)

    sess._bridge = SimpleNamespace(is_connected=lambda: True, scp_upload=_endless_upload)
    monkeypatch.setattr("cashcontrol.core.ssh.TRANSFER_POLL_INTERVAL", 0.02)

    with pytest.raises(TimeoutError, match="exceeded"):
        await sess.upload_file(
            str(tmp_path / "local.bin"), "/tmp/remote.bin", timeout=0.5
        )


@pytest.mark.asyncio
async def test_transfer_without_connection_raises():
    sess, _ = _transfer_session()
    sess._bridge = SimpleNamespace(is_connected=lambda: False)

    with pytest.raises(SSHConnectionError):
        await sess.upload_file("local.bin", "/tmp/remote.bin")
