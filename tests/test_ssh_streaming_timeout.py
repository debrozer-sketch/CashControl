"""Таймауты и стриминг execute через мост.

Кусок 3а: общий deadline и terminate процесса живут в ядре (cc-ssh,
Rust-тесты); здесь — оркестрация Python: перевод StreamEnd-таймаута
в TimeoutError, доставка строк в on_line, паритет результата.
"""

from __future__ import annotations

import pytest
from tests._ssh_fakes import install

from cashcontrol.core import ssh as ssh_mod


def _stream_result(bridge, *, exit_code: int, stderr: str = "", lines: list[str] | None = None) -> None:
    for line in lines or []:
        bridge.events.append({"type": "stream_line", "id": 42, "line": line})
    bridge.events.append(
        {"type": "stream_end", "id": 42, "exit_code": exit_code, "stderr": stderr}
    )


async def test_streaming_normal_completion(monkeypatch) -> None:
    bridge = install(monkeypatch, ssh_mod)
    s = ssh_mod.SSHSession(host="1.2.3.4")
    bridge.connected = True
    seen: list[str] = []
    _stream_result(bridge, exit_code=0, lines=["alpha", "beta"])

    result = await s.execute_streaming("tar -v", 600, on_line=seen.append)

    assert seen == ["alpha", "beta"]
    assert result.exit_code == 0 and result.success
    assert result.stdout == "alphabeta"
    assert bridge.stream_calls == [("tar -v", 600.0)]


async def test_streaming_timeout_raises(monkeypatch) -> None:
    """StreamEnd с маркером таймаута ядра — asyncio.TimeoutError (паритет _3)."""
    bridge = install(monkeypatch, ssh_mod)
    s = ssh_mod.SSHSession(host="1.2.3.4")
    bridge.connected = True
    _stream_result(
        bridge, exit_code=-1, stderr=ssh_mod._KERNEL_STREAM_TIMEOUT_TEXT
    )

    with pytest.raises(TimeoutError):
        await s.execute_streaming("tar -v", 600)


async def test_streaming_command_failure_is_result_not_exception(monkeypatch) -> None:
    """Ненулевой exit_code команды — результат, а не исключение."""
    bridge = install(monkeypatch, ssh_mod)
    s = ssh_mod.SSHSession(host="1.2.3.4")
    bridge.connected = True
    _stream_result(bridge, exit_code=2, stderr="tar: error")

    result = await s.execute_streaming("tar -v", 600)

    assert result.exit_code == 2
    assert not result.success
    assert result.stderr == "tar: error"


async def test_streaming_disconnect_during_run(monkeypatch) -> None:
    bridge = install(monkeypatch, ssh_mod)
    s = ssh_mod.SSHSession(host="1.2.3.4")
    bridge.connected = True
    bridge.events.append({"type": "disconnected", "reason": "сеть умерла"})

    with pytest.raises(ssh_mod.SSHConnectionError):
        await s.execute_streaming("tar -v", 600)


async def test_streaming_ignores_foreign_stream_ids(monkeypatch) -> None:
    bridge = install(monkeypatch, ssh_mod)
    s = ssh_mod.SSHSession(host="1.2.3.4")
    bridge.connected = True
    bridge.events.append({"type": "stream_line", "id": 7, "line": "чужая"})
    _stream_result(bridge, exit_code=0, lines=["своя"])

    result = await s.execute_streaming("cmd", 600)

    assert result.stdout == "своя"


async def test_streaming_not_connected_raises(monkeypatch) -> None:
    install(monkeypatch, ssh_mod)
    s = ssh_mod.SSHSession(host="1.2.3.4")

    with pytest.raises(ssh_mod.SSHConnectionError):
        await s.execute_streaming("cmd", 600)
