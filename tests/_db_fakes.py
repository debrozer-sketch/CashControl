"""Общие подмены моста cashcore.DbSession для тестов DBSession.

Ядро (connect/query/cancel) в тестах не поднимается: DBSession
тестируется на уровне оркестрации Python — перевод ошибок, порядок
вызовов, блокировки жизненного цикла. Замена ставится monkeypatch'ем
``db_mod._make_bridge`` (паттерн _ssh_fakes).
"""

from __future__ import annotations

import time
from collections import deque


class FakeDbBridge:
    """Контракт cashcore.DbSession без ядра и сети."""

    def __init__(self, *, connect_error: str | None = None) -> None:
        self.kwargs: dict = {}
        self.connected = False
        self.connect_error = connect_error
        self.connect_calls: list[list[str]] = []
        self.execute_calls: list[str] = []
        self.execute_errors: deque[str | None] = deque()
        self.execute_results: deque[list[list]] = deque()
        self.disconnected_count = 0
        self.terminated = False
        # Имитация задержки handshake (секунды, поток моста).
        self.slow_connect = 0.0

    def connect(self, passwords: list[str]) -> str:
        self.connect_calls.append(list(passwords))
        if self.slow_connect:
            time.sleep(self.slow_connect)
        if self.connect_error:
            raise RuntimeError(self.connect_error)
        self.connected = True
        return passwords[0] if passwords else ""

    def execute(self, sql: str) -> list[list]:
        self.execute_calls.append(sql)
        if self.execute_errors:
            error = self.execute_errors.popleft()
            if error is not None:
                raise RuntimeError(error)
        if self.execute_results:
            return self.execute_results.popleft()
        return [[1]]

    def is_connected(self) -> bool:
        return self.connected

    @property
    def last_password(self) -> str | None:
        return None

    def disconnect(self) -> None:
        self.connected = False
        self.disconnected_count += 1

    def terminate(self) -> None:
        self.connected = False
        self.terminated = True


def install(
    monkeypatch, db_mod, *, connect_error: str | None = None
) -> FakeDbBridge:
    """Подменить _make_bridge и вернуть созданный FakeDbBridge."""
    bridge = FakeDbBridge(connect_error=connect_error)

    def _factory(
        host, port, login, database, connect_timeout_s, query_timeout_s
    ):
        bridge.kwargs = {
            "host": host,
            "port": port,
            "login": login,
            "database": database,
            "connect_timeout_s": connect_timeout_s,
            "query_timeout_s": query_timeout_s,
        }
        return bridge

    monkeypatch.setattr(db_mod, "_make_bridge", _factory)
    return bridge
