"""Терминальный child на kernel-мосте (срез 3б, задача 3).

Контракты:
- SSHConnection ходит через _make_bridge -> cashcore.SshSession:
  connect([пароль]) в asyncio.to_thread, ошибки моста -> типизированные
  исключения, TOFU-врата ставятся до connect.
- PtyStream адаптирует PtyBridge (poll-модель QTimer) под прежний
  интерфейс сессии: start/stop/resize(rows, cols)/write_sync/is_running.
"""

from __future__ import annotations

import asyncio

import pytest

pytest.importorskip("PySide6")

from cashcontrol.builtin.ssh_terminal_launcher import builtin_terminal_root

pytestmark = pytest.mark.skipif(
    not builtin_terminal_root().is_dir(),
    reason="vendored builtin/terminal is not present",
)


@pytest.fixture
def conn_module():
    root = builtin_terminal_root()
    import sys

    if str(root) not in sys.path:
        sys.path.insert(0, str(root))
    import core.connection as conn

    return conn


def _pty_stream(conn_module, conn, **kwargs):
    import core.pty as pty_mod

    return pty_mod.PtyStream(conn, **kwargs)


# ---- SSHConnection ----


def _connection(conn_module, known_hosts=None, password="secret"):
    return conn_module.SSHConnection(
        host="172.17.11.1",
        username="tc",
        port=22,
        password=password,
        known_hosts_path=known_hosts,
        connect_timeout=15.0,
        keepalive_interval=15.0,
    )


def test_connect_passes_profile_password_to_bridge(conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge()
    calls = install(monkeypatch, bridge)
    conn = _connection(conn_module, known_hosts=None)

    asyncio.run(conn.connect())

    assert bridge.connect_calls == 1
    assert bridge.connect_passwords == ["secret"]
    assert conn.successful_password == "secret"
    assert conn.is_connected
    assert calls == [("172.17.11.1", 22, "tc", "", 15.0, 15.0)]


def test_connect_without_password_sends_empty_list(conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge()
    install(monkeypatch, bridge)
    conn = _connection(conn_module, password=None)

    asyncio.run(conn.connect())

    assert bridge.connect_passwords == []
    assert conn.successful_password is None


def test_connect_registers_hostkey_gate_before_handshake(conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge()
    install(monkeypatch, bridge)
    conn = _connection(conn_module)

    asyncio.run(conn.connect())

    assert bridge.hostkey_handler is not None


@pytest.mark.parametrize(
    ("kernel_error", "expected"),
    [
        ("host_key_mismatch: changed key", ConnectionError),
        ("connect_timeout: deadline", TimeoutError),
        ("auth_failed: password", PermissionError),
        ("transport: reset", ConnectionError),
    ],
)
def test_connect_maps_kernel_errors(conn_module, monkeypatch, kernel_error, expected):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge(connect_error=kernel_error)
    install(monkeypatch, bridge)
    conn = _connection(conn_module)

    with pytest.raises(expected):
        asyncio.run(conn.connect())


def test_hostkey_gate_rejects_changed_key(conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge()
    install(monkeypatch, bridge)
    conn = _connection(conn_module)

    asyncio.run(conn.connect())
    accepted, forget = bridge.hostkey_handler("changed", "AAAAOLD", "ssh-ed25519", 256, "FP")

    assert (accepted, forget) == (False, False)
    assert conn._hostkey_changed is True


def test_mismatch_error_message_distinguishes_changed_and_rejected(
    conn_module, monkeypatch
):
    from _pty_fakes import FakeSshBridge, install

    # врата не видели changed -> отказ врата = отмена первого подключения
    bridge = FakeSshBridge(connect_error="host_key_mismatch: rejected")
    install(monkeypatch, bridge)
    conn = _connection(conn_module)

    with pytest.raises(ConnectionError, match="не принят"):
        asyncio.run(conn.connect())

    # врата видели changed -> сообщение про смену ключа
    class GateThenFailBridge(FakeSshBridge):
        def connect(self, passwords):
            # ядро зовёт врата в ходе handshake, затем поднимает mismatch
            self.hostkey_handler("changed", "AAAAOLD", "ssh-ed25519", 256, "FP")
            raise RuntimeError("host_key_mismatch: rejected")

    install(monkeypatch, GateThenFailBridge())
    conn2 = _connection(conn_module)

    with pytest.raises(ConnectionError, match="изменился"):
        asyncio.run(conn2.connect())


def test_hostkey_gate_without_dialog_auto_trusts(conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    from cashcontrol.core import hostkey_confirm

    bridge = FakeSshBridge()
    install(monkeypatch, bridge)
    conn = _connection(conn_module)

    asyncio.run(conn.connect())
    saved = hostkey_confirm.get_handler()
    try:
        hostkey_confirm.set_handler(None)
        accepted, _ = bridge.hostkey_handler("unknown", None, "ssh-ed25519", 256, "FP")
    finally:
        hostkey_confirm.set_handler(saved)

    assert accepted is True


def test_hostkey_gate_asks_registered_handler(conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    from cashcontrol.core import hostkey_confirm

    bridge = FakeSshBridge()
    install(monkeypatch, bridge)
    conn = _connection(conn_module)
    saved = hostkey_confirm.get_handler()
    asked: list[str] = []

    async def handler(info):
        asked.append(info.fingerprint)
        return False

    async def scenario():
        await conn.connect()
        try:
            hostkey_confirm.set_handler(handler)
            # прод-семантика: врата зовёт worker-поток ядра (to_thread),
            # решению разрешено блокироваться на futures.result()
            accepted, _ = await asyncio.to_thread(
                bridge.hostkey_handler, "unknown", None, "ssh-ed25519", 256, "FPXYZ"
            )
        finally:
            hostkey_confirm.set_handler(saved)
        return accepted

    accepted = asyncio.run(scenario())

    assert asked == ["FPXYZ"]
    assert accepted is False


def test_close_disconnects_and_is_terminal(conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge()
    install(monkeypatch, bridge)
    conn = _connection(conn_module)

    asyncio.run(conn.connect())
    asyncio.run(conn.close())

    assert bridge.disconnected == 1
    assert not conn.is_connected
    with pytest.raises(RuntimeError):
        asyncio.run(conn.connect())


# ---- PtyStream (адаптер поверх PtyBridge) ----


def test_pty_start_opens_bridge_channel(qapp, conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge()
    install(monkeypatch, bridge)
    conn = _connection(conn_module)
    asyncio.run(conn.connect())

    outputs: list[str] = []
    pty = _pty_stream(conn_module,
        conn, rows=30, cols=120, term_type="xterm",
        on_output=outputs.append, on_closed=lambda code: None,
    )
    pty.start()

    assert bridge.opened_ptys, "PTY-канал ядра не открыт"
    assert bridge.opened_ptys[0].open_args == (120, 30, "xterm")
    pty.stop()


def test_pty_poll_feeds_output_and_closed_once(qapp, conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    events = [
        {"type": "pty_data", "text": "hello "},
        {"type": "pty_data", "text": "мир"},
        {"type": "pty_closed", "exit_code": 7, "reason": "session closed"},
    ]
    bridge = FakeSshBridge(pty_events=events)
    install(monkeypatch, bridge)
    conn = _connection(conn_module)
    asyncio.run(conn.connect())

    outputs: list[str] = []
    closed: list = []
    pty = _pty_stream(conn_module, conn, on_output=outputs.append, on_closed=closed.append)
    pty.start()

    # таймер не ждём: вычитываем напрямую
    for _ in range(8):
        pty._poll()
        if closed:
            break

    assert outputs == ["hello ", "мир"]
    assert closed == [7]
    # повторный poll после закрытия не дублирует on_closed
    pty._poll()
    assert closed == [7]
    pty.stop()


def test_pty_write_sync_encodes_utf8(qapp, conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge()
    install(monkeypatch, bridge)
    conn = _connection(conn_module)
    asyncio.run(conn.connect())

    pty = _pty_stream(conn_module, conn, on_output=lambda t: None)
    pty.start()
    pty.write_sync("ls\n")

    assert bridge.opened_ptys[0].written == [b"ls\n"]
    pty.stop()


def test_pty_resize_swaps_to_cols_rows(qapp, conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge()
    install(monkeypatch, bridge)
    conn = _connection(conn_module)
    asyncio.run(conn.connect())

    pty = _pty_stream(conn_module, conn, on_output=lambda t: None)
    pty.start()
    pty.resize(30, 120)

    assert bridge.opened_ptys[0].resized == [(120, 30)]
    pty.stop()


def test_pty_stop_closes_bridge_channel(qapp, conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge()
    install(monkeypatch, bridge)
    conn = _connection(conn_module)
    asyncio.run(conn.connect())

    pty = _pty_stream(conn_module, conn, on_output=lambda t: None)
    pty.start()
    pty.stop()

    assert bridge.opened_ptys[0].closed
    assert not pty.is_running


def test_pty_open_error_propagates(qapp, conn_module, monkeypatch):
    from _pty_fakes import FakeSshBridge, install

    bridge = FakeSshBridge(pty_error="pty_already_open: busy")
    install(monkeypatch, bridge)
    conn = _connection(conn_module)
    asyncio.run(conn.connect())

    pty = _pty_stream(conn_module, conn, on_output=lambda t: None)
    with pytest.raises(RuntimeError):
        pty.start()

