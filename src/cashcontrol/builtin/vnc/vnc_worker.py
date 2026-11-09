"""RFB-воркер: весь сокетный ввод-вывод в фоновом потоке.

Worker не трогает QWidget и QImage: события уходят в GUI-поток через
_WorkerEventBridge. Кадр буфера рисует владеющий им GUI-поток.
"""

from __future__ import annotations

import contextlib
import logging
import queue
import socket
import struct
import threading
import time
from typing import TYPE_CHECKING

from cashcontrol.builtin.vnc.vnc_protocol import (
    _DEFAULT_DEPTH_IDX,
    _Cmd,
    _depth_preset,
    _VNCError,
    _WorkerStoppedError,
)

if TYPE_CHECKING:
    from collections.abc import Callable

logger = logging.getLogger("cashcontrol.builtin.vnc.worker")

try:  # нативный конвертер (Rust, native/vncpix); numpy — фолбэк
    from cashcontrol.builtin.vnc import vncpix as _vncpix

    _native_converter = _vncpix.to_rgba32
except ImportError:  # pragma: no cover — окружение без собранного .pyd
    _native_converter = None


class _VNCWorker(threading.Thread):
    """Minimal RFB client worker.

    ``SetPixelFormat`` is serialized with framebuffer requests.  There is at
    most one outstanding FramebufferUpdateRequest; this is important when a
    colour mode changes because an already requested response must be decoded
    with the *old* format before the new format is sent to the server.
    """

    CONNECT_TIMEOUT = 10.0
    SOCK_TIMEOUT = 0.1
    KEEP_ALIVE = 0.2
    PARTIAL_READ_TIMEOUT = 30.0
    MAX_FRAMEBUFFER_PIXELS = 64_000_000  # 64M RGBA pixels ≈ 244 MiB
    MAX_SERVER_TEXT = 1_048_576

    def __init__(
        self,
        host: str,
        port: int,
        cmd_queue: queue.Queue[tuple],
        cbs: dict[str, Callable],
        depth_idx: int = _DEFAULT_DEPTH_IDX,
    ) -> None:
        super().__init__(daemon=True, name="VNCWorker")
        self.host = host
        self.port = port
        self._q = cmd_queue
        self._cbs = cbs
        _depth_preset(depth_idx)  # validate before the worker thread starts
        self._depth_idx = depth_idx
        self._pending_depth_idx: int | None = None
        self._pending_full_update = False
        self._update_outstanding = False
        self._last_request_at = 0.0

        self._sock: socket.socket | None = None
        self._socket_lock = threading.Lock()
        self._stop_event = threading.Event()
        self._buf = bytearray()

        self.fb_w = 0
        self.fb_h = 0

        # Palette for 8-bit mode (RGB tuples).  numpy cache is created only
        # if an 8-bit frame really needs it.
        self._palette: list[tuple[int, int, int]] = [(0, 0, 0)] * 256
        self._palette_np = None

    # ── lifecycle ─────────────────────────────────────────────────────────

    def stop(self) -> None:
        """Ask the thread to stop and actively unblock recv()/sendall()."""
        self._stop_event.set()
        self._close_socket()

    def run(self) -> None:
        try:
            self._connect()
            self._handshake()
            self._raise_if_stopped()

            # The GUI allocates its QImage only after this event.  Queue order
            # guarantees that it happens before any following frame event.
            self._cb("on_connected", self.fb_w, self.fb_h)
            self._send_pixel_format()
            self._send_encodings()
            self._request_update(incremental=False)

            sock = self._socket_or_raise()
            sock.settimeout(self.SOCK_TIMEOUT)
            self._main_loop()
        except _WorkerStoppedError:
            pass
        except Exception as exc:
            if not self._stop_event.is_set():
                message = str(exc) or "Неизвестная ошибка VNC"
                logger.error(
                    "[VNC worker] exception on %s: %s",
                    self.host,
                    message,
                    exc_info=True,
                )
                self._cb("on_error", message)
        finally:
            self._cleanup()
            self._cb("on_disconnected")

    def _connect(self) -> None:
        self._raise_if_stopped()
        try:
            sock = socket.create_connection(
                (self.host, self.port), timeout=self.CONNECT_TIMEOUT
            )
            sock.settimeout(self.CONNECT_TIMEOUT)
        except OSError as exc:
            if self._stop_event.is_set():
                raise _WorkerStoppedError from exc
            raise _VNCError(f"Нет соединения: {exc}") from exc

        # ``stop()`` may have run while create_connection() was blocking.
        with self._socket_lock:
            stopped = self._stop_event.is_set()
            if not stopped:
                self._sock = sock
        if stopped:
            with contextlib.suppress(OSError):
                sock.close()
            raise _WorkerStoppedError

    def _handshake(self) -> None:
        version = self._recv_required(12, "версии RFB")
        if not version.startswith(b"RFB ") or not version.endswith(b"\n"):
            raise _VNCError("Сервер прислал некорректную версию RFB")
        try:
            major = int(version[4:7])
            minor = int(version[8:11])
        except ValueError as exc:
            raise _VNCError("Сервер прислал некорректную версию RFB") from exc
        if major != 3:
            raise _VNCError(f"Неподдерживаемая версия RFB: {version!r}")

        # RFB 3.3 has a different security handshake.  x11vnc normally uses
        # 3.8, but accepting 3.3/3.7 makes the client less fragile.
        negotiated_minor = 8 if minor >= 8 else 7 if minor >= 7 else 3
        self._sendall(f"RFB 003.{negotiated_minor:03d}\n".encode("ascii"))

        if negotiated_minor == 3:
            security_type = struct.unpack(
                "!I", self._recv_required(4, "типа аутентификации")
            )[0]
            if security_type == 0:
                raise _VNCError(f"Сервер отказал: {self._read_failure_reason()}")
            if security_type != 1:
                raise _VNCError(self._unsupported_security_message(security_type))
            # RFB 3.3 with security type None has no SecurityResult message.
        else:
            security_count = self._recv_required(1, "списка аутентификации")[0]
            if security_count == 0:
                raise _VNCError(f"Сервер отказал: {self._read_failure_reason()}")
            security_types = self._recv_required(
                security_count, "списка аутентификации"
            )
            if 1 not in security_types:
                if 2 in security_types:
                    raise _VNCError(
                        "Сервер требует пароль VNC; запустите x11vnc с -nopw"
                    )
                listed = ", ".join(str(item) for item in security_types)
                raise _VNCError(
                    f"Неподдерживаемый тип аутентификации VNC: {listed}"
                )

            self._sendall(b"\x01")  # SecurityType: None
            result = struct.unpack(
                "!I", self._recv_required(4, "результата аутентификации")
            )[0]
            if result != 0:
                reason = self._read_failure_reason() if negotiated_minor >= 8 else ""
                suffix = f": {reason}" if reason else ""
                raise _VNCError(f"Ошибка аутентификации VNC{suffix}")

        self._sendall(b"\x01")  # ClientInit: shared=1
        header = self._recv_required(24, "заголовка рабочего стола")
        self.fb_w, self.fb_h = struct.unpack("!HH", header[:4])
        self._validate_framebuffer_size(self.fb_w, self.fb_h)

        name_len = struct.unpack("!I", header[20:24])[0]
        if name_len > self.MAX_SERVER_TEXT:
            raise _VNCError("Сервер прислал слишком длинное имя рабочего стола")
        if name_len:
            self._recv_required(name_len, "имени рабочего стола")

    @staticmethod
    def _unsupported_security_message(security_type: int) -> str:
        if security_type == 2:
            return "Сервер требует пароль VNC; запустите x11vnc с -nopw"
        return f"Неподдерживаемый тип аутентификации VNC: {security_type}"

    def _read_failure_reason(self) -> str:
        length = struct.unpack("!I", self._recv_required(4, "причины отказа"))[0]
        if length > self.MAX_SERVER_TEXT:
            return "слишком длинное сообщение сервера"
        return self._recv_required(length, "причины отказа").decode(
            errors="replace"
        ) if length else "без пояснения"

    # ── main loop / commands ──────────────────────────────────────────────

    def _main_loop(self) -> None:
        while not self._stop_event.is_set():
            self._drain_queue()
            self._raise_if_stopped()
            self._maybe_apply_pending_control()

            if (
                not self._update_outstanding
                and time.monotonic() - self._last_request_at >= self.KEEP_ALIVE
            ):
                self._request_update(incremental=True)

            try:
                # Only waiting for a *new message type* is allowed to time
                # out.  Once a type byte is received, nested reads wait for
                # the rest of that message, so a split TCP packet cannot
                # desynchronise the RFB stream.
                self._recv_message()
            except TimeoutError:
                continue

    def _drain_queue(self) -> None:
        """Send queued input, coalescing only mouse-move commands.

        Press/release/wheel events retain their order.  Coalescing movement
        prevents a long drag on a slow connection from building an unbounded
        latency queue.
        """
        latest_motion: tuple | None = None

        def flush_motion() -> None:
            nonlocal latest_motion
            if latest_motion is not None:
                self._send_pointer(
                    int(latest_motion[1]),
                    int(latest_motion[2]),
                    int(latest_motion[3]),
                )
                latest_motion = None

        while True:
            try:
                cmd = self._q.get_nowait()
            except queue.Empty:
                break
            if not cmd:
                continue

            command_type = cmd[0]
            if command_type == _Cmd.DISCONNECT:
                self.stop()
                return

            if command_type == _Cmd.POINTER_EVENT:
                # Fifth item is private metadata: True means a pure move.
                is_motion = len(cmd) > 4 and bool(cmd[4])
                if is_motion:
                    latest_motion = cmd
                    continue
                flush_motion()
                self._send_pointer(int(cmd[1]), int(cmd[2]), int(cmd[3]))
                continue

            flush_motion()
            if command_type == _Cmd.KEY_EVENT:
                self._send_key(bool(cmd[1]), int(cmd[2]))
            elif command_type == _Cmd.FULL_UPDATE:
                self._pending_full_update = True
            elif command_type == _Cmd.SET_DEPTH:
                self._request_depth(int(cmd[1]))

        flush_motion()

    def _request_depth(self, idx: int) -> None:
        _depth_preset(idx)  # validate command data before mutating state
        if idx == self._depth_idx:
            # A second click may cancel a not-yet-applied depth request.
            self._pending_depth_idx = None
            return
        self._pending_depth_idx = idx

    def _maybe_apply_pending_control(self) -> None:
        """Apply deferred SetPixelFormat/full-update at a message boundary."""
        if self._update_outstanding:
            return

        if self._pending_depth_idx is not None:
            self._depth_idx = self._pending_depth_idx
            self._pending_depth_idx = None
            self._pending_full_update = False
            self._send_pixel_format()
            self._request_update(incremental=False)
            return

        if self._pending_full_update:
            self._pending_full_update = False
            self._request_update(incremental=False)

    # ── client-to-server RFB messages ─────────────────────────────────────

    def _send_pixel_format(self) -> None:
        preset = _depth_preset(self._depth_idx)
        pixel_format = struct.pack(
            "!BBBBHHHBBB3x",
            preset.bpp,
            preset.depth,
            0,  # little-endian pixels on the wire
            preset.true_colour,
            preset.r_max,
            preset.g_max,
            preset.b_max,
            preset.r_shift,
            preset.g_shift,
            preset.b_shift,
        )
        self._sendall(b"\x00\x00\x00\x00" + pixel_format)

    def _send_encodings(self) -> None:
        message = struct.pack("!BxH", 2, 3)
        message += struct.pack("!i", 1)  # CopyRect
        message += struct.pack("!i", 0)  # Raw
        message += struct.pack("!i", -223)  # DesktopSize
        self._sendall(message)

    def _request_update(self, incremental: bool) -> None:
        if self._update_outstanding:
            if not incremental:
                self._pending_full_update = True
            return
        if self.fb_w <= 0 or self.fb_h <= 0:
            raise _VNCError("Сервер сообщил недопустимый размер рабочего стола")
        self._sendall(
            struct.pack(
                "!BBHHHH",
                3,
                1 if incremental else 0,
                0,
                0,
                self.fb_w,
                self.fb_h,
            )
        )
        self._update_outstanding = True
        self._last_request_at = time.monotonic()

    def _send_key(self, down: bool, keysym: int) -> None:
        self._sendall(struct.pack("!BBxxI", 4, 1 if down else 0, keysym & 0xFFFFFFFF))

    def _send_pointer(self, x: int, y: int, mask: int) -> None:
        if self.fb_w <= 0 or self.fb_h <= 0:
            return
        x = max(0, min(x, self.fb_w - 1))
        y = max(0, min(y, self.fb_h - 1))
        self._sendall(struct.pack("!BBHH", 5, mask & 0xFF, x, y))

    # ── server-to-client RFB messages ─────────────────────────────────────

    def _recv_message(self) -> None:
        message_type = self._recv(1, allow_idle_timeout=True)
        if message_type is None:
            raise OSError("VNC-сервер закрыл соединение")

        message_id = message_type[0]
        if message_id == 0:
            self._handle_update()
        elif message_id == 1:
            self._handle_colormap()
        elif message_id == 2:
            self._cb("on_bell")
        elif message_id == 3:
            self._handle_server_cut_text()
        else:
            raise _VNCError(f"Неподдерживаемое сообщение RFB: {message_id}")

    def _handle_server_cut_text(self) -> None:
        header = self._recv_or_closed(7)
        length = struct.unpack("!xxxI", header)[0]
        # Clipboard contents are not exposed by this widget, but every byte
        # must be consumed.  The old min(n, 65536) read left long texts in the
        # stream and made the next byte look like a message type.
        if length > self.MAX_SERVER_TEXT:
            raise _VNCError("Сервер прислал слишком длинный текст буфера обмена")
        self._discard(length)

    def _handle_colormap(self) -> None:
        """Handle SetColourMapEntries for 8-bit indexed mode."""
        header = self._recv_or_closed(5)
        first, count = struct.unpack("!xHH", header)
        for offset in range(count):
            entry = self._recv_or_closed(6)
            red, green, blue = struct.unpack("!HHH", entry)
            palette_idx = first + offset
            if palette_idx < len(self._palette):
                self._palette[palette_idx] = (red >> 8, green >> 8, blue >> 8)
        # Rebuild lazily: colour-map messages can arrive in 16/32-bit mode,
        # where allocating numpy data would be wasteful.
        self._palette_np = None

    def _handle_update(self) -> None:
        header = self._recv_or_closed(3)
        rectangle_count = struct.unpack("!xH", header)[0]
        bpp = _depth_preset(self._depth_idx).bpp

        for _ in range(rectangle_count):
            rect_header = self._recv_or_closed(12)
            x, y, width, height, encoding = struct.unpack("!HHHHi", rect_header)

            if encoding == 0:  # Raw
                if width == 0 or height == 0:
                    continue
                pixels = width * height
                if pixels > self.MAX_FRAMEBUFFER_PIXELS:
                    raise _VNCError("Сервер прислал слишком большой VNC-кадр")
                raw = self._recv_or_closed(pixels * (bpp // 8))
                rgba = self._to_rgba32(raw, width, height, bpp)
                self._cb("on_frame_update", x, y, width, height, rgba)
            elif encoding == 1:  # CopyRect
                source = self._recv_or_closed(4)
                source_x, source_y = struct.unpack("!HH", source)
                self._cb(
                    "on_copy_rect", x, y, width, height, source_x, source_y
                )
            elif encoding == -223:  # DesktopSize
                self._validate_framebuffer_size(width, height)
                self.fb_w, self.fb_h = width, height
                self._cb("on_desktop_resize", width, height)
            else:
                # We only advertised Raw, CopyRect and DesktopSize.  Continuing
                # without consuming an unknown encoding would corrupt framing.
                raise _VNCError(f"Сервер прислал незапрошенное RFB-кодирование: {encoding}")

        self._update_outstanding = False
        self._maybe_apply_pending_control()

    def _validate_framebuffer_size(self, width: int, height: int) -> None:
        if width <= 0 or height <= 0 or width * height > self.MAX_FRAMEBUFFER_PIXELS:
            raise _VNCError(f"Недопустимый размер рабочего стола VNC: {width}×{height}")

    # ── pixel conversion ──────────────────────────────────────────────────

    def _to_rgba32(self, raw: bytes, width: int, height: int, bpp: int) -> bytes:
        """Convert a Raw RFB rectangle to host-order BGRX/RGB32 bytes.

        Предпочтителен нативный конвертер (Rust, native/vncpix): те же
        форматы, без numpy в рантайме. numpy — фолбэк для окружений
        без собранного .pyd.  The 32-bit preset deliberately has B/G/R
        shifts 0/8/16 and little-endian wire order, so it is already
        exactly QImage.Format_RGB32 byte layout and needs no copy.
        """
        if _native_converter is not None:
            palette = self._palette if bpp == 8 else None
            return _native_converter(raw, width, height, bpp, palette)

        import numpy as np

        pixel_count = width * height
        if bpp == 32:
            return raw

        if bpp == 16:
            values = np.frombuffer(raw, dtype="<u2", count=pixel_count).astype(
                np.uint32, copy=False
            )
            red5 = (values >> 11) & 0x1F
            green6 = (values >> 5) & 0x3F
            blue5 = values & 0x1F
            # Bit replication gives the full 0..255 range rather than dark
            # colours with the low bits permanently zeroed.
            red = (red5 << 3) | (red5 >> 2)
            green = (green6 << 2) | (green6 >> 4)
            blue = (blue5 << 3) | (blue5 >> 2)
            packed = blue | (green << 8) | (red << 16) | np.uint32(0xFF000000)
            return packed.astype("<u4", copy=False).tobytes()

        if bpp == 8:
            if self._palette_np is None:
                self._palette_np = np.asarray(self._palette, dtype=np.uint8)
            indexes = np.frombuffer(raw, dtype=np.uint8, count=pixel_count)
            rgb = self._palette_np[indexes]  # (pixels, 3), RGB order
            result = np.empty((pixel_count, 4), dtype=np.uint8)
            result[:, 0] = rgb[:, 2]  # B
            result[:, 1] = rgb[:, 1]  # G
            result[:, 2] = rgb[:, 0]  # R
            result[:, 3] = 0xFF
            return result.tobytes()

        raise _VNCError(f"Неподдерживаемая глубина пикселя VNC: {bpp}")

    # ── socket helpers ────────────────────────────────────────────────────

    def _socket_or_raise(self) -> socket.socket:
        with self._socket_lock:
            sock = self._sock
        if sock is None:
            if self._stop_event.is_set():
                raise _WorkerStoppedError
            raise OSError("Сокет VNC закрыт")
        return sock

    def _sendall(self, data: bytes) -> None:
        self._raise_if_stopped()
        try:
            self._socket_or_raise().sendall(data)
        except OSError as exc:
            if self._stop_event.is_set():
                raise _WorkerStoppedError from exc
            raise _VNCError(f"Ошибка отправки данных VNC: {exc}") from exc

    def _recv(
        self,
        count: int,
        *,
        allow_idle_timeout: bool = False,
    ) -> bytes | None:
        """Read exactly ``count`` bytes without losing RFB message framing.

        ``allow_idle_timeout`` is used only for a fresh server-message byte.
        A timeout inside a known message is retried, otherwise a packet split
        between TCP reads would make the next header byte look like a new RFB
        message.  ``stop()`` closes the socket, so these retries remain
        interruptible.
        """
        if count < 0:
            raise ValueError("Нельзя получить отрицательное число байтов")
        if count == 0:
            return b""

        initial_buffered = len(self._buf)
        last_progress = time.monotonic()
        while len(self._buf) < count:
            self._raise_if_stopped()
            try:
                # Deliberately read a substantial chunk even for a small
                # header.  Subsequent headers/raw data are served from _buf.
                chunk = self._socket_or_raise().recv(65_536)
            except TimeoutError:
                if allow_idle_timeout and len(self._buf) == initial_buffered:
                    raise
                if time.monotonic() - last_progress >= self.PARTIAL_READ_TIMEOUT:
                    raise _VNCError("Таймаут при получении неполного сообщения VNC") from None
                continue
            except OSError as exc:
                if self._stop_event.is_set():
                    raise _WorkerStoppedError from exc
                raise _VNCError(f"Ошибка чтения данных VNC: {exc}") from exc

            if not chunk:
                return None
            self._buf.extend(chunk)
            last_progress = time.monotonic()

        data = bytes(self._buf[:count])
        del self._buf[:count]
        return data

    def _recv_required(self, count: int, what: str) -> bytes:
        try:
            data = self._recv(count)
        except TimeoutError as exc:
            raise _VNCError(f"Таймаут при получении {what}") from exc
        if data is None:
            if self._stop_event.is_set():
                raise _WorkerStoppedError
            raise _VNCError(f"Сервер закрыл соединение при получении {what}")
        return data

    def _recv_or_closed(self, count: int) -> bytes:
        data = self._recv(count)
        if data is None:
            if self._stop_event.is_set():
                raise _WorkerStoppedError
            raise OSError("VNC-сервер закрыл соединение")
        return data

    def _discard(self, count: int) -> None:
        while count:
            chunk_size = min(count, 65_536)
            self._recv_or_closed(chunk_size)
            count -= chunk_size

    def _raise_if_stopped(self) -> None:
        if self._stop_event.is_set():
            raise _WorkerStoppedError

    def _close_socket(self) -> None:
        with self._socket_lock:
            sock, self._sock = self._sock, None
        if sock is not None:
            with contextlib.suppress(OSError):
                sock.shutdown(socket.SHUT_RDWR)
            with contextlib.suppress(OSError):
                sock.close()

    def _cleanup(self) -> None:
        self._close_socket()
        self._buf.clear()

    def _cb(self, name: str, *args: object) -> None:
        callback = self._cbs.get(name)
        if callback is not None:
            with contextlib.suppress(Exception):
                callback(*args)

