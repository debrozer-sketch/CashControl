"""Общие подмены моста cashcore.SshSession для тестов SSHSession.

Ядро (connect/exec/streaming/TOFU) в тестах не поднимается: SSHSession
тестируется на уровне оркестрации Python — перевод ошибок, порядок
вызовов, стриминг-насос. Замена ставится monkeypatch'ем
``ssh_mod._make_bridge``.
"""

from __future__ import annotations

from collections import deque


class FakeBridge:
    """Контракт cashcore.SshSession без ядра и сети."""

    def __init__(self, *, connect_error: str | None = None) -> None:
        self.kwargs: dict = {}
        self.connected = False
        self.connect_error = connect_error
        self.connect_calls: list[list[str]] = []
        self.execute_calls: list[tuple[str, float | None]] = []
        self.execute_error: str | None = None
        self.execute_result = {"exit_code": 0, "success": True, "stdout": "", "stderr": ""}
        self.stream_calls: list[tuple[str, float | None]] = []
        self.stream_error: str | None = None
        self.events: deque[dict] = deque()
        self.hostkey_handlers: list = []
        self.disconnected_count = 0
        self.aborted = False

    def set_hostkey_handler(self, callback) -> None:
        self.hostkey_handlers.append(callback)

    def connect(self, passwords: list[str]) -> str:
        self.connect_calls.append(list(passwords))
        if self.connect_error:
            raise RuntimeError(self.connect_error)
        self.connected = True
        return passwords[0] if passwords else ""

    def execute(self, command: str, timeout_s: float | None = None) -> dict:
        self.execute_calls.append((command, timeout_s))
        if self.execute_error:
            raise RuntimeError(self.execute_error)
        return dict(self.execute_result)

    def execute_streaming(self, command: str, timeout_s: float | None = None) -> int:
        self.stream_calls.append((command, timeout_s))
        if self.stream_error:
            raise RuntimeError(self.stream_error)
        return 42

    def poll(self) -> dict | None:
        return self.events.popleft() if self.events else None

    def is_connected(self) -> bool:
        return self.connected

    def disconnect(self) -> None:
        self.connected = False
        self.disconnected_count += 1

    def abort(self) -> None:
        self.connected = False
        self.aborted = True

    def forget_host_key(self) -> int:
        return 1


def install(monkeypatch, ssh_mod, *, connect_error: str | None = None) -> FakeBridge:
    """Подменить _make_bridge и вернуть созданный FakeBridge."""
    bridge = FakeBridge(connect_error=connect_error)

    def _factory(host, kh_path, port, username, connect_timeout_s, exec_timeout_s):
        bridge.kwargs = {
            "host": host,
            "kh_path": str(kh_path),
            "port": port,
            "username": username,
            "connect_timeout_s": connect_timeout_s,
            "exec_timeout_s": exec_timeout_s,
        }
        return bridge

    monkeypatch.setattr(ssh_mod, "_make_bridge", _factory)
    return bridge
