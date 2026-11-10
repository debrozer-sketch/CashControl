"""Мост cashcore.VncSession против in-process мок RFB-сервера."""

from __future__ import annotations

import contextlib
import socket
import threading

import pytest

from cashcontrol.core.native.vnc import VncSession


def _recvn(conn: socket.socket, count: int) -> bytes:
    """Ровно count байт: TCP recv возвращает «до N», моку нужен точный кадр."""
    data = b""
    while len(data) < count:
        chunk = conn.recv(count - len(data))
        if not chunk:
            raise OSError("mock server: клиент закрылся")
        data += chunk
    return data


class MockRfbServer:
    """RFB 3.8, security None, 4x2 BGRX32; один raw-кадр, затем тишина."""

    def __init__(self) -> None:
        self.error: OSError | None = None
        self._srv = socket.socket()
        self._srv.bind(("127.0.0.1", 0))
        self._srv.listen(1)
        self.port: int = self._srv.getsockname()[1]
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None

    def start(self) -> None:
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()

    def stop(self) -> None:
        self._stop.set()
        with contextlib.suppress(OSError):
            self._srv.close()
        if self.error is not None:
            raise AssertionError(f"mock server упал: {self.error!r}")

    def _run(self) -> None:
        try:
            conn, _ = self._srv.accept()
        except OSError:
            return
        try:
            with conn:
                conn.settimeout(5)
                conn.sendall(b"RFB 003.008\n")
                _recvn(conn, 12)
                conn.sendall(b"\x01\x01")  # число security-типов, тип None
                _recvn(conn, 1)
                conn.sendall(b"\x00\x00\x00\x00")  # SecurityResult OK
                _recvn(conn, 1)  # ClientInit (shared)
                # ServerInit: 4x2, bpp 32, depth 24, BE=0, truecolour=1,
                # max 255 (RGB), shifts 16/8/0, pad 3, имя "mock"
                conn.sendall(
                    b"\x00\x04\x00\x02\x20\x18\x00\x01"
                    b"\x00\xff\x00\xff\x00\xff"
                    b"\x10\x08\x00"
                    b"\x00\x00\x00"
                )
                conn.sendall((4).to_bytes(4, "big") + b"mock")
                # SetEncodings (16 байт) + первый запрос кадра (10 байт)
                _recvn(conn, 16)
                _recvn(conn, 10)
                update = (
                    b"\x00\x00" + (1).to_bytes(2, "big")  # type, pad, 1 rect
                    + (0).to_bytes(2, "big") + (0).to_bytes(2, "big")
                    + (4).to_bytes(2, "big") + (2).to_bytes(2, "big")
                    + (0).to_bytes(4, "big")  # Raw
                    + bytes([0, 0, 255, 255]) * 8  # 8 пикселей BGRX
                )
                conn.sendall(update)
                while not self._stop.is_set():
                    try:
                        if not conn.recv(4096):
                            break
                    except (TimeoutError, OSError):
                        break
        except OSError as exc:
            self.error = exc



@pytest.fixture
def mock_server():
    server = MockRfbServer()
    server.start()
    yield server
    server.stop()


def test_session_connect_frame_close(mock_server):
    session = VncSession()
    try:
        session.start("127.0.0.1", mock_server.port, "bpp32")

        events: list[dict] = []
        deadline = __import__("time").monotonic() + 5
        while len(events) < 2 and __import__("time").monotonic() < deadline:
            event = session.poll()
            if event is not None:
                events.append(event)

        types = [e["type"] for e in events]
        assert types[:2] == ["connected", "frame"], events
        assert events[0]["width"] == 4 and events[0]["height"] == 2

        frame = events[1]
        assert frame["patches"][0]["width"] == 4
        assert frame["patches"][0]["height"] == 2
        # первый пиксель: BGRX 00 00 FF FF -> rgba 255 0 0 255
        assert frame["patches"][0]["rgba"][:4] == bytes([255, 0, 0, 255])
    finally:
        session.close()


def test_session_close_before_connect_is_safe():
    session = VncSession()
    session.close()  # без start — не падает
    assert session.poll() is None


