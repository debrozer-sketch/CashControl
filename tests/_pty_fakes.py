"""Фейки kernel-моста для тестов терминального child'а (срез 3б).

Паттерн как в _db_fakes.py: install(monkeypatch) подменяет фабрику
``_make_bridge`` в terminal.core.connection и возвращает записывающий
фейк. Никакого rust-модуля: всё чистые питоновские объекты.
"""

from __future__ import annotations


class FakePtyBridge:
    """Двойник cashcore.PtyBridge: write/resize/close/poll/is_alive."""

    def __init__(self, events: list[dict] | None = None) -> None:
        self.events = list(events or [])
        self.written: list[bytes] = []
        self.resized: list[tuple[int, int]] = []
        self.closed = False
        self.open_args: tuple[int, int, str] | None = None

    def write(self, data: bytes) -> None:
        self.written.append(bytes(data))

    def resize(self, cols: int, rows: int) -> None:
        self.resized.append((cols, rows))

    def close(self) -> None:
        self.closed = True

    def poll(self) -> dict | None:
        if self.events:
            return self.events.pop(0)
        return None

    def is_alive(self) -> bool:
        return not self.closed


class FakeSshBridge:
    """Двойник cashcore.SshSession: connect/is_connected/disconnect/open_pty."""

    def __init__(
        self,
        *,
        connect_error: str | None = None,
        pty_events: list[dict] | None = None,
        pty_error: str | None = None,
    ) -> None:
        self.hostkey_handler = None
        self.connect_passwords: list[str] | None = None
        self.connect_calls = 0
        self.disconnected = 0
        self.is_connected_value = False
        self.connect_error = connect_error
        self.pty_events = pty_events or []
        self.pty_error = pty_error
        self.opened_ptys: list[FakePtyBridge] = []

    # ---- bridge API ----

    def set_hostkey_handler(self, callback) -> None:
        self.hostkey_handler = callback

    def connect(self, passwords: list[str]) -> str:
        self.connect_calls += 1
        self.connect_passwords = list(passwords)
        if self.connect_error is not None:
            raise RuntimeError(self.connect_error)
        self.is_connected_value = True
        return passwords[0] if passwords else ""

    def is_connected(self) -> bool:
        return self.is_connected_value

    def disconnect(self) -> None:
        self.disconnected += 1
        self.is_connected_value = False

    def open_pty(self, cols: int, rows: int, term: str):
        if self.pty_error is not None:
            raise RuntimeError(self.pty_error)
        pty = FakePtyBridge(self.pty_events)
        pty.open_args = (cols, rows, term)
        self.opened_ptys.append(pty)
        return pty


def install(monkeypatch, bridge: FakeSshBridge) -> list[tuple]:
    """Подменить фабрику моста; возвращает список аргументов фабрики.

    Child импортируется как ``core.connection`` (runtime-root в
    sys.path), а не как cashcontrol.builtin.terminal.core.connection:
    подменять нужно тот же объект модуля.
    """
    import sys

    conn_mod = sys.modules.get("core.connection")
    if conn_mod is None:
        import importlib

        conn_mod = importlib.import_module(
            "cashcontrol.builtin.terminal.core.connection"
        )
    calls: list[tuple] = []

    def factory(host, port, username, known_hosts_path, connect_timeout, keepalive):
        calls.append((host, port, username, known_hosts_path, connect_timeout, keepalive))
        return bridge

    monkeypatch.setattr(conn_mod, "_make_bridge", factory)
    return calls
