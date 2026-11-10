"""
VNC Preview — pure-Python RFB client with colour-depth buttons.

Quality buttons (horizontal, below VNC area, inside VncPreviewWidget):
  [ 8 бит ]  [ 16 бит ]  [ 32 бит ]

All RFB socket I/O is confined to ``_VNCWorker`` (vnc_worker.py): the worker
never touches a QWidget or QImage, it posts small events through a Qt signal
bridge and the GUI thread owns the framebuffer and paints it. RFB-механика
(пресеты глубины, команды, keysym) живёт в vnc_protocol.py; здесь остались
виджеты: встроенный просмотр, окно клиента и кнопка предпросмотра.
"""
from __future__ import annotations

import asyncio
import contextlib
import queue
import subprocess
import threading
import time
from collections import deque
from pathlib import Path
from typing import TYPE_CHECKING, override

from PySide6.QtCore import QObject, QPoint, QRect, Qt, QTimer, Signal, Slot
from PySide6.QtGui import (
    QColor,
    QImage,
    QKeyEvent,
    QMouseEvent,
    QPainter,
    QPaintEvent,
    QWheelEvent,
)
from PySide6.QtWidgets import (
    QHBoxLayout,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

from cashcontrol.builtin.vnc.vnc_protocol import (
    _DEFAULT_DEPTH_IDX,
    _DEPTH_PRESETS,
    _SERVER_READY_TIMEOUT,
    _VNC_START_DELAY,
    _WHEEL_DOWN_MASK,
    _WHEEL_UP_MASK,
    _Cmd,
    _configured_vnc_port,
    _ConnState,
    _depth_preset,
    _qt_to_keysym,
    _x11vnc_cmd,
)
from cashcontrol.builtin.vnc.vnc_worker import _VNCWorker
from cashcontrol.infrastructure.audit_logger import audit_log, get_logger
from cashcontrol.infrastructure.config_manager import ConfigManager

if TYPE_CHECKING:
    from collections.abc import Callable

    from cashcontrol.core.session import CashSession

logger = get_logger()

# Сильные ссылки на открытые окна просмотра: окно живёт дольше превью,
# и без ссылки PySide собирает его GC-ом — вспышка и исчезновение.
_HELD_WINDOWS: list = []


# ══════════════════════════════════════════════════════════════════════════════
# EMBEDDED VNC WIDGET
# ══════════════════════════════════════════════════════════════════════════════

class _WorkerEventBridge(QObject):
    """Qt-owned wake-up signal for a Python worker-thread event deque."""

    events_ready = Signal()


class EmbeddedVNCWidget(QWidget):
    """Framebuffer widget; all QImage/QPainter work happens in the GUI thread."""

    state_changed = Signal(str, str)
    _MAX_EVENTS_PER_TICK = 256

    def __init__(
        self,
        ip: str,
        port: int | None = None,
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._ip = ip
        # Порт берётся из настроек, а не зашит в 5900. Раньше здесь стояла
        # константа, и смена порта в настройках расходилась с тем, куда
        # подключается встроенный просмотр: внешний клиент уходил на новый
        # порт, встроенный — на старый, и они не видели одну картинку.
        self._port = _configured_vnc_port() if port is None else int(port)
        self._depth_idx = _DEFAULT_DEPTH_IDX
        self._worker: _VNCWorker | None = None
        self._retiring_workers: set[_VNCWorker] = set()
        self._q: queue.Queue[tuple] = queue.Queue()
        self._generation = 0
        self._pending_connect = False
        self._closing = False

        # Worker callbacks append only Python data while holding this short
        # mutex.  They never create QImage, mutate widget state, or start a
        # QTimer from a foreign thread.
        self._worker_events: deque[tuple[int, str, tuple[object, ...]]] = deque()
        self._event_lock = threading.Lock()
        self._event_scheduled = False
        self._event_bridge = _WorkerEventBridge(self)
        self._event_bridge.events_ready.connect(
            self._drain_worker_events,
            Qt.ConnectionType.QueuedConnection,
        )

        self._state = _ConnState.DISCONNECTED
        self._fb: QImage | None = None
        self._fb_w = 0
        self._fb_h = 0
        self._pending_updates: list[tuple] = []
        self._btn_mask = 0
        self._last_fb_pos = QPoint(0, 0)
        self._pressed_keysyms: dict[int, int] = {}

        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        self.setMouseTracking(True)
        self.setAttribute(Qt.WidgetAttribute.WA_OpaquePaintEvent)
        self.setMinimumSize(160, 120)
        self.setStyleSheet("background:#1a1a2e;")

        self._paint_timer = QTimer(self)
        self._paint_timer.setSingleShot(True)
        self._paint_timer.setInterval(16)  # batch to at most ~60 framebuffer paints/s
        self._paint_timer.timeout.connect(self._apply_updates)

        self._retire_timer = QTimer(self)
        self._retire_timer.setSingleShot(True)
        self._retire_timer.setInterval(50)
        self._retire_timer.timeout.connect(self._reap_workers)

    # ── lifecycle ─────────────────────────────────────────────────────────

    def set_depth(self, idx: int) -> None:
        """Select a preset and apply it live when a worker is connected."""
        _depth_preset(idx)
        if idx == self._depth_idx:
            return
        self._depth_idx = idx
        worker = self._worker
        if worker is not None and worker.is_alive():
            self._q.put((_Cmd.SET_DEPTH, idx))

    def connect_vnc(self) -> None:
        """Start one worker, retiring an older worker without GUI-thread join()."""
        if self._closing:
            return

        self._generation += 1
        self._pending_connect = True
        self._clear_framebuffer()
        self._state = _ConnState.CONNECTING
        self.state_changed.emit("connecting", f"⏳ Подключение к {self._ip}…")
        self.update()

        if self._worker is not None:
            self._retire_active_worker()
        self._start_pending_connection()

    def disconnect_vnc(self) -> None:
        """Stop the active worker and invalidate all of its queued callbacks."""
        if self._closing:
            return

        self._generation += 1
        self._pending_connect = False
        self._release_remote_input()
        self._retire_active_worker()
        self._clear_framebuffer()
        self._state = _ConnState.DISCONNECTED
        self.state_changed.emit("idle", f"🖥  Нажмите «Подключить»\n{self._ip}")
        self.update()

    def _start_pending_connection(self) -> None:
        if not self._pending_connect or self._closing or self._worker is not None:
            return
        if any(worker.is_alive() for worker in self._retiring_workers):
            self._schedule_reap()
            return

        # Join only known-dead threads.  This never blocks the GUI while a
        # socket is alive and avoids launching two workers for one preview.
        self._reap_workers(start_pending=False)
        if any(worker.is_alive() for worker in self._retiring_workers):
            self._schedule_reap()
            return

        self._pending_connect = False
        self._q = queue.Queue()
        generation = self._generation
        worker = _VNCWorker(
            self._ip,
            self._port,
            self._q,
            self._worker_callbacks(generation),
            depth_idx=self._depth_idx,
        )
        self._worker = worker
        try:
            worker.start()
        except Exception as exc:
            self._worker = None
            self._state = _ConnState.ERROR
            self.state_changed.emit("error", f"⚠  Не удалось запустить VNC: {exc}")
            self.update()

    def _retire_active_worker(self) -> None:
        worker, self._worker = self._worker, None
        if worker is None:
            return
        self._retiring_workers.add(worker)
        worker.stop()  # closes the socket and unblocks recv immediately
        self._schedule_reap()

    def _schedule_reap(self) -> None:
        if not self._closing and not self._retire_timer.isActive():
            self._retire_timer.start()

    def _reap_workers(self, *, start_pending: bool = True) -> None:
        alive = False
        for worker in tuple(self._retiring_workers):
            if worker.is_alive():
                alive = True
                continue
            # A zero-time join only releases Thread resources after is_alive
            # has become false; it cannot freeze the Qt event loop.
            with contextlib.suppress(RuntimeError):
                worker.join(timeout=0)
            self._retiring_workers.discard(worker)

        if self._closing:
            return
        if alive:
            self._schedule_reap()
        elif start_pending and self._pending_connect:
            self._start_pending_connection()

    @property
    def is_connected(self) -> bool:
        return (
            self._worker is not None
            and self._worker.is_alive()
            and self._state == _ConnState.CONNECTED
        )

    @property
    def conn_state(self) -> int:
        """Public read-only access to the internal connection state."""
        return self._state

    # ── worker → GUI bridge ───────────────────────────────────────────────

    def _worker_callbacks(self, generation: int) -> dict[str, Callable]:
        return {
            "on_connected": lambda width, height: self._enqueue_worker_event(
                generation, "connected", width, height
            ),
            "on_disconnected": lambda: self._enqueue_worker_event(
                generation, "disconnected"
            ),
            "on_error": lambda message: self._enqueue_worker_event(
                generation, "error", message
            ),
            "on_frame_update": lambda x, y, width, height, data: self._enqueue_worker_event(
                generation, "frame", x, y, width, height, data
            ),
            "on_copy_rect": lambda x, y, width, height, sx, sy: self._enqueue_worker_event(
                generation, "copy", x, y, width, height, sx, sy
            ),
            "on_desktop_resize": lambda width, height: self._enqueue_worker_event(
                generation, "resize", width, height
            ),
            "on_bell": lambda: self._enqueue_worker_event(generation, "bell"),
        }

    def _enqueue_worker_event(
        self,
        generation: int,
        kind: str,
        *payload: object,
    ) -> None:
        if self._closing:
            return
        should_emit = False
        with self._event_lock:
            if self._closing:
                return
            self._worker_events.append((generation, kind, payload))
            if not self._event_scheduled:
                self._event_scheduled = True
                should_emit = True
        if should_emit:
            # Signal emission is thread-safe and, with QueuedConnection,
            # invokes _drain_worker_events in this widget's GUI thread.
            with contextlib.suppress(RuntimeError):
                self._event_bridge.events_ready.emit()

    @Slot()
    def _drain_worker_events(self) -> None:
        if self._closing:
            return

        processed = 0
        while processed < self._MAX_EVENTS_PER_TICK:
            with self._event_lock:
                if not self._worker_events:
                    self._event_scheduled = False
                    return
                generation, kind, payload = self._worker_events.popleft()
            self._handle_worker_event(generation, kind, payload)
            processed += 1

        # Keep the notification flag set while this continuation is queued.
        # A worker that appends in the meantime need not enqueue another Qt
        # event, and no wake-up can be lost.
        QTimer.singleShot(0, self._drain_worker_events)

    def _handle_worker_event(
        self,
        generation: int,
        kind: str,
        payload: tuple[object, ...],
    ) -> None:
        # A stopped/replaced worker is permitted to finish later.  Its events
        # must never overwrite the state or image of a newer connection.
        if self._closing or generation != self._generation:
            return

        if kind == "connected":
            width, height = int(payload[0]), int(payload[1])
            self._fb_w, self._fb_h = width, height
            self._fb = QImage(width, height, QImage.Format.Format_RGBA8888)
            if self._fb.isNull():
                self._state = _ConnState.ERROR
                self.state_changed.emit("error", "⚠  Не удалось выделить буфер VNC")
                self._retire_active_worker()
            else:
                self._fb.fill(Qt.GlobalColor.black)
                self._state = _ConnState.CONNECTED
                self.state_changed.emit("connected", "● подключено")
            self._pending_updates.clear()
            self.update()
            return

        if kind == "error":
            self._state = _ConnState.ERROR
            self.state_changed.emit("error", f"⚠  {payload[0]}")
            self.update()
            return

        if kind == "disconnected":
            worker, self._worker = self._worker, None
            if worker is not None:
                self._retiring_workers.add(worker)
                self._schedule_reap()
            # The server has dropped the client state, so local bookkeeping
            # must not leak a pressed modifier/button into a later reconnect.
            self._btn_mask = 0
            self._pressed_keysyms.clear()
            if self._state != _ConnState.ERROR:
                self._state = _ConnState.DISCONNECTED
                self.state_changed.emit(
                    "idle", f"🖥  Нажмите «Подключить»\n{self._ip}"
                )
            self.update()
            return

        if kind == "resize":
            width, height = int(payload[0]), int(payload[1])
            self._fb_w, self._fb_h = width, height
            self._fb = QImage(width, height, QImage.Format.Format_RGBA8888)
            if self._fb.isNull():
                self._state = _ConnState.ERROR
                self.state_changed.emit("error", "⚠  Не удалось изменить размер буфера VNC")
                self._retire_active_worker()
            else:
                self._fb.fill(Qt.GlobalColor.black)
            self._pending_updates.clear()
            self.update()
            return

        if kind == "frame":
            if self._state != _ConnState.CONNECTED or self._fb is None:
                return
            x, y, width, height, data = payload
            width, height = int(width), int(height)
            if (
                width <= 0
                or height <= 0
                or not isinstance(data, bytes)
                or len(data) != width * height * 4
            ):
                return
            self._pending_updates.append(("raw", int(x), int(y), width, height, data))
            self._schedule_paint()
            return

        if kind == "copy":
            if self._state != _ConnState.CONNECTED or self._fb is None:
                return
            x, y, width, height, sx, sy = (int(value) for value in payload)
            if width > 0 and height > 0:
                self._pending_updates.append(("copy", x, y, width, height, sx, sy))
                self._schedule_paint()
            return

        # "bell" is deliberately consumed without a GUI side effect.

    # ── framebuffer updates / painting (GUI thread only) ──────────────────

    @Slot()
    def _schedule_paint(self) -> None:
        if not self._paint_timer.isActive():
            self._paint_timer.start()

    @Slot()
    def _apply_updates(self) -> None:
        if self._fb is None or not self._pending_updates:
            return

        # Detach the batch before QPainter starts.  Worker callbacks only add
        # to _worker_events, then this GUI-thread bridge adds to
        # _pending_updates, so no framebuffer lock is needed and the worker is
        # never blocked by painting.
        updates, self._pending_updates = self._pending_updates, []
        framebuffer = self._fb
        dirty: QRect | None = None
        painter = QPainter(framebuffer)
        try:
            for item in updates:
                if item[0] == "raw":
                    _, x, y, width, height, data = item
                    source = QImage(
                        data,
                        width,
                        height,
                        width * 4,
                        QImage.Format.Format_RGBA8888,
                    )
                    if not source.isNull():
                        painter.drawImage(x, y, source)
                        rect = QRect(x, y, width, height).intersected(framebuffer.rect())
                        dirty = rect if dirty is None else dirty.united(rect)
                else:  # CopyRect
                    _, x, y, width, height, source_x, source_y = item
                    source_rect = QRect(source_x, source_y, width, height).intersected(
                        framebuffer.rect()
                    )
                    if source_rect.isEmpty():
                        continue
                    # Copy first: CopyRect regions may overlap, and painting a
                    # framebuffer onto itself is not guaranteed to have memmove
                    # semantics across all Qt paint engines.
                    source = framebuffer.copy(source_rect)
                    destination_x = x + source_rect.x() - source_x
                    destination_y = y + source_rect.y() - source_y
                    painter.drawImage(destination_x, destination_y, source)
                    rect = QRect(
                        destination_x,
                        destination_y,
                        source.width(),
                        source.height(),
                    ).intersected(framebuffer.rect())
                    dirty = rect if dirty is None else dirty.united(rect)
        finally:
            painter.end()

        if dirty is not None and not dirty.isEmpty():
            self.update(self._fb_rect_to_widget(dirty))

    def _clear_framebuffer(self) -> None:
        self._fb = None
        self._fb_w = 0
        self._fb_h = 0
        self._pending_updates.clear()

    def _target_rect(self) -> QRect:
        if self._fb is None or self._fb.isNull() or self.width() <= 0 or self.height() <= 0:
            return QRect()
        framebuffer_width, framebuffer_height = self._fb.width(), self._fb.height()
        if framebuffer_width <= 0 or framebuffer_height <= 0:
            return QRect()
        scale = min(self.width() / framebuffer_width, self.height() / framebuffer_height)
        display_width = max(1, round(framebuffer_width * scale))
        display_height = max(1, round(framebuffer_height * scale))
        return QRect(
            (self.width() - display_width) // 2,
            (self.height() - display_height) // 2,
            display_width,
            display_height,
        )

    def _fb_rect_to_widget(self, source: QRect) -> QRect:
        """Map one framebuffer dirty rect to a slightly expanded widget rect."""
        target = self._target_rect()
        if target.isEmpty() or self._fb is None:
            return self.rect()
        clipped = source.intersected(self._fb.rect())
        if clipped.isEmpty():
            return QRect()

        framebuffer_width, framebuffer_height = self._fb.width(), self._fb.height()
        left = target.x() + clipped.x() * target.width() // framebuffer_width
        top = target.y() + clipped.y() * target.height() // framebuffer_height
        right = target.x() + (
            (clipped.x() + clipped.width()) * target.width() + framebuffer_width - 1
        ) // framebuffer_width
        bottom = target.y() + (
            (clipped.y() + clipped.height()) * target.height() + framebuffer_height - 1
        ) // framebuffer_height

        # Smooth scaling samples neighbouring source pixels, hence one pixel
        # of padding around the mapped destination dirty area.
        return QRect(left - 1, top - 1, right - left + 2, bottom - top + 2).intersected(
            self.rect()
        )

    @override
    def paintEvent(self, event: QPaintEvent) -> None:
        painter = QPainter(self)
        try:
            # WA_OpaquePaintEvent means we must fill every exposed portion.
            painter.fillRect(event.rect(), QColor("#1a1a2e"))
            framebuffer = self._fb
            if framebuffer is not None and not framebuffer.isNull():
                target = self._target_rect()
                if not target.isEmpty():
                    painter.setClipRegion(event.region())
                    painter.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform, True)
                    # This avoids allocating framebuffer.scaled(...) on every
                    # paint; Qt rasterizes directly into the clipped dirty area.
                    painter.drawImage(target, framebuffer, framebuffer.rect())
            elif self._state == _ConnState.CONNECTING:
                painter.setPen(QColor("#888"))
                painter.drawText(
                    self.rect(),
                    Qt.AlignmentFlag.AlignCenter,
                    f"⏳  Подключение…\n{self._ip}",
                )
            elif self._state == _ConnState.ERROR:
                painter.setPen(QColor("#f44336"))
                painter.drawText(
                    self.rect(),
                    Qt.AlignmentFlag.AlignCenter,
                    "⚠  Ошибка подключения VNC",
                )
        finally:
            painter.end()

    # ── mouse / keyboard ──────────────────────────────────────────────────

    def _to_fb(self, pos: QPoint) -> tuple[int, int]:
        if self._fb_w <= 0 or self._fb_h <= 0 or self.width() <= 0 or self.height() <= 0:
            return 0, 0
        scale = min(self.width() / self._fb_w, self.height() / self._fb_h)
        if scale <= 0:
            return 0, 0
        origin_x = (self.width() - int(self._fb_w * scale)) // 2
        origin_y = (self.height() - int(self._fb_h * scale)) // 2
        x = int((pos.x() - origin_x) / scale)
        y = int((pos.y() - origin_y) / scale)
        return (
            max(0, min(x, self._fb_w - 1)),
            max(0, min(y, self._fb_h - 1)),
        )

    def _queue_pointer(self, x: int, y: int, mask: int, *, motion: bool = False) -> None:
        self._last_fb_pos = QPoint(x, y)
        self._q.put((_Cmd.POINTER_EVENT, x, y, mask, motion))

    @override
    def mousePressEvent(self, event: QMouseEvent) -> None:
        if not self.is_connected:
            event.ignore()
            return
        self.setFocus(Qt.FocusReason.MouseFocusReason)
        button = event.button()
        if button == Qt.MouseButton.LeftButton:
            self._btn_mask |= 1
        elif button == Qt.MouseButton.MiddleButton:
            self._btn_mask |= 2
        elif button == Qt.MouseButton.RightButton:
            self._btn_mask |= 4
        x, y = self._to_fb(event.position().toPoint())
        self._queue_pointer(x, y, self._btn_mask)
        event.accept()

    @override
    def mouseReleaseEvent(self, event: QMouseEvent) -> None:
        if not self.is_connected:
            event.ignore()
            return
        button = event.button()
        if button == Qt.MouseButton.LeftButton:
            self._btn_mask &= ~1
        elif button == Qt.MouseButton.MiddleButton:
            self._btn_mask &= ~2
        elif button == Qt.MouseButton.RightButton:
            self._btn_mask &= ~4
        x, y = self._to_fb(event.position().toPoint())
        self._queue_pointer(x, y, self._btn_mask)
        event.accept()

    @override
    def mouseMoveEvent(self, event: QMouseEvent) -> None:
        if not self.is_connected:
            event.ignore()
            return
        x, y = self._to_fb(event.position().toPoint())
        self._queue_pointer(x, y, self._btn_mask, motion=True)
        event.accept()

    @override
    def wheelEvent(self, event: QWheelEvent) -> None:
        if not self.is_connected:
            event.ignore()
            return
        delta = event.angleDelta().y()
        if delta == 0:
            event.ignore()
            return
        x, y = self._to_fb(event.position().toPoint())
        wheel_mask = _WHEEL_UP_MASK if delta > 0 else _WHEEL_DOWN_MASK
        self._queue_pointer(x, y, self._btn_mask | wheel_mask)
        self._queue_pointer(x, y, self._btn_mask)
        event.accept()

    @override
    def keyPressEvent(self, event: QKeyEvent) -> None:
        if not self.is_connected or event.isAutoRepeat():
            event.ignore()
            return
        keysym = _qt_to_keysym(event.key(), event.text(), event.modifiers())
        if keysym:
            count = self._pressed_keysyms.get(keysym, 0)
            self._pressed_keysyms[keysym] = count + 1
            if count == 0:
                self._q.put((_Cmd.KEY_EVENT, True, keysym))
            event.accept()
        else:
            event.ignore()

    @override
    def keyReleaseEvent(self, event: QKeyEvent) -> None:
        if not self.is_connected or event.isAutoRepeat():
            event.ignore()
            return
        keysym = _qt_to_keysym(event.key(), event.text(), event.modifiers())
        if keysym:
            count = self._pressed_keysyms.get(keysym, 0)
            if count <= 1:
                self._pressed_keysyms.pop(keysym, None)
                self._q.put((_Cmd.KEY_EVENT, False, keysym))
            else:
                self._pressed_keysyms[keysym] = count - 1
            event.accept()
        else:
            event.ignore()

    @override
    def focusOutEvent(self, event) -> None:
        # Do not leave a remote mouse button/modifier pressed if the operator
        # clicks another tab or a dialog steals focus.
        self._release_remote_input()
        super().focusOutEvent(event)

    def _release_remote_input(self) -> None:
        if self.is_connected:
            if self._btn_mask:
                self._queue_pointer(
                    self._last_fb_pos.x(), self._last_fb_pos.y(), 0
                )
            for keysym in self._pressed_keysyms:
                self._q.put((_Cmd.KEY_EVENT, False, keysym))
        self._btn_mask = 0
        self._pressed_keysyms.clear()

    def cleanup(self) -> None:
        """Stop networking without allowing late worker callbacks into Qt."""
        if self._closing:
            return
        self._closing = True
        self._generation += 1
        self._pending_connect = False
        self._paint_timer.stop()
        self._retire_timer.stop()
        self._release_remote_input()
        self._retire_active_worker()
        for worker in tuple(self._retiring_workers):
            worker.stop()
        self._clear_framebuffer()
        with self._event_lock:
            self._worker_events.clear()
            self._event_scheduled = False

        # Socket close normally makes this immediate.  Keep cleanup bounded in
        # case create_connection() is still inside the OS connect timeout.
        deadline = time.monotonic() + 0.2
        for worker in tuple(self._retiring_workers):
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            with contextlib.suppress(RuntimeError):
                worker.join(timeout=remaining)


# ══════════════════════════════════════════════════════════════════════════════
# VncClientWindow — separate top-level window for the built-in viewer
# ══════════════════════════════════════════════════════════════════════════════


class VncClientWindow(QWidget):
    """Separate window hosting the built-in VNC viewer.

    Created once per session and reused: closing only hides the window and
    disconnects the viewer (the worker thread is retired).  Esc is sent to the
    remote cash keyboard, so fullscreen is toggled with the header buttons.
    """

    closed = Signal()

    def update_ip(self, ip: str) -> None:
        self.setWindowTitle(f"CashControl — VNC {ip}")

    _SS_HDR = (
        "QPushButton {"
        "  background: rgba(40,40,60,0.85);"
        "  color: #e8eaf6;"
        "  border: 1px solid rgba(120,120,160,0.5);"
        "  border-radius: 5px;"
        "  padding: 4px 12px;"
        "}"
        "QPushButton:hover { background: rgba(70,70,100,0.9); }"
    )

    def __init__(
        self,
        ip: str,
        depth_idx: int = _DEFAULT_DEPTH_IDX,
        port: int | None = None,
        parent: QWidget | None = None,
    ) -> None:
        # Самостоятельное окно: закрывается и сворачивается независимо от
        # программы. Свой AppUserModelID отделяет кнопку от кнопки
        # программы, чтобы клики по панели задач не активировали VNC
        # вместо главного окна.
        super().__init__(parent, Qt.WindowType.Window)
        from cashcontrol.gui.window_identity import set_window_aumid
        set_window_aumid(self, 'CashControlTeam.CashControl.VNC')
        self.setWindowTitle(f"CashControl — VNC {ip}")
        self.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose, False)
        self.resize(1024, 700)
        from cashcontrol.gui.app_icon import apply_window_icon
        apply_window_icon(self)

        self._viewer = EmbeddedVNCWidget(ip, port, parent=self)

        self._depth_idx = depth_idx
        self._depth_btns: list[QPushButton] = []

        header = QWidget(self)
        header_layout = QHBoxLayout(header)
        header_layout.setContentsMargins(6, 4, 6, 4)
        header_layout.setSpacing(6)

        for idx, preset in enumerate(_DEPTH_PRESETS):
            button = QPushButton(preset.label, header)
            button.setStyleSheet(_SS_BTN_NORMAL)
            button.setFixedHeight(20)
            button.setMinimumWidth(52)
            button.setToolTip(preset.tooltip)
            button.setCursor(Qt.CursorShape.PointingHandCursor)
            button.clicked.connect(
                lambda _checked=False, selected_idx=idx: self._on_depth_clicked(
                    selected_idx
                )
            )
            header_layout.addWidget(button)
            self._depth_btns.append(button)
        self._update_depth_buttons()

        header_layout.addStretch()

        self._btn_toggle = QPushButton("⛶  На весь экран", header)
        self._btn_toggle.setStyleSheet(self._SS_HDR)
        self._btn_toggle.clicked.connect(self._toggle_fullscreen)
        header_layout.addWidget(self._btn_toggle)

        self._btn_close = QPushButton("Закрыть", header)
        self._btn_close.setStyleSheet(self._SS_HDR)
        self._btn_close.setToolTip("Закрыть окно и отключить просмотр")
        self._btn_close.clicked.connect(self.close)
        header_layout.addWidget(self._btn_close)

        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(0)
        layout.addWidget(header)
        layout.addWidget(self._viewer, stretch=1)

    @property
    def viewer(self) -> EmbeddedVNCWidget:
        return self._viewer

    def show_client(self, fullscreen: bool) -> None:
        if fullscreen:
            self.showFullScreen()
        else:
            self.showNormal()
            self.resize(1024, 700)
        self._sync_toggle_text()
        self.raise_()
        self.activateWindow()
        self._viewer.setFocus()

    def closeEvent(self, event) -> None:
        self._viewer.disconnect_vnc()
        self.closed.emit()
        self.hide()
        event.ignore()

    def _toggle_fullscreen(self) -> None:
        if self.isFullScreen():
            self.showNormal()
        else:
            self.showFullScreen()
        self._sync_toggle_text()
        self.raise_()
        self.activateWindow()

    def _on_depth_clicked(self, idx: int) -> None:
        _depth_preset(idx)
        if idx == self._depth_idx:
            return
        self._depth_idx = idx
        self._viewer.set_depth(idx)
        self._update_depth_buttons()
        logger.info(
            "[VNC] detached depth changed to %s", _depth_preset(idx).label
        )

    def _update_depth_buttons(self) -> None:
        for idx, button in enumerate(self._depth_btns):
            button.setStyleSheet(
                _SS_BTN_ACTIVE if idx == self._depth_idx else _SS_BTN_NORMAL
            )

    def _sync_toggle_text(self) -> None:
        self._btn_toggle.setText(
            "⛶  Свернуть окно" if self.isFullScreen() else "⛶  На весь экран"
        )


# ══════════════════════════════════════════════════════════════════════════════
# VncPreviewWidget — container with depth buttons below VNC area
# ══════════════════════════════════════════════════════════════════════════════

_SS_BTN_NORMAL = (
    "QPushButton {"
    "  background: rgba(40,40,60,0.75);"
    "  color: #b0b8d0;"
    "  border: 1px solid rgba(160,170,200,0.25);"
    "  border-radius: 4px;"
    "  font-size: 11px;"
    "  font-weight: normal;"
    "  padding: 0 6px;"
    "}"
    "QPushButton:hover {"
    "  background: rgba(76,100,180,0.55);"
    "  color: #ffffff;"
    "  border-color: rgba(120,150,240,0.6);"
    "}"
)

_SS_BTN_ACTIVE = (
    "QPushButton {"
    "  background: rgba(76,163,245,0.85);"
    "  color: #ffffff;"
    "  border: 1px solid rgba(76,163,245,1.0);"
    "  border-radius: 4px;"
    "  font-size: 11px;"
    "  font-weight: bold;"
    "  padding: 0 6px;"
    "}"
)

_SS_DEPTH_BAR = (
    "background: rgba(20,20,35,0.6);"
    "border-top: 1px solid rgba(255,255,255,0.08);"
)


class VncPreviewWidget(QWidget):
    """VNC preview container with 8/16/32-bit colour-mode buttons."""

    state_changed = Signal(str, str)

    def __init__(self, ip: str, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._ip = ip
        self._config = ConfigManager()
        self._session: CashSession | None = None
        self._task: asyncio.Task | None = None
        self._depth_idx = self._default_depth_idx()
        self._client_window: VncClientWindow | None = None
        # Кто-то снаружи (SessionManager) закрывает внешний просмотрщик вместе
        # с вкладкой. Проставляется через set_process_sink.
        self._process_sink: Callable[[str, subprocess.Popen], None] | None = None

        self._vnc = EmbeddedVNCWidget(ip, parent=self)
        self._vnc.state_changed.connect(self._on_vnc_state)
        self._vnc.set_depth(self._depth_idx)

        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(0)
        layout.addWidget(self._vnc, stretch=1)

        depth_bar = QWidget(self)
        depth_bar.setFixedHeight(28)
        depth_bar.setStyleSheet(_SS_DEPTH_BAR)
        bar_layout = QHBoxLayout(depth_bar)
        bar_layout.setContentsMargins(6, 3, 6, 3)
        bar_layout.setSpacing(4)

        self._depth_btns: list[QPushButton] = []
        for idx, preset in enumerate(_DEPTH_PRESETS):
            button = QPushButton(preset.label, depth_bar)
            button.setFixedHeight(20)
            button.setMinimumWidth(52)
            button.setToolTip(preset.tooltip)
            button.setCursor(Qt.CursorShape.PointingHandCursor)
            button.clicked.connect(
                lambda _checked=False, selected_idx=idx: self._on_depth_clicked(
                    selected_idx
                )
            )
            bar_layout.addWidget(button)
            self._depth_btns.append(button)

        bar_layout.addStretch()
        layout.addWidget(depth_bar)
        self._update_depth_buttons()

    # ── asyncio task management ────────────────────────────────────────────

    def _spawn_task(self, coro) -> None:
        """Replace an in-flight task, avoiding overlapping SSH/start flows."""
        self._cancel_task()
        task = asyncio.ensure_future(coro)
        self._task = task

        def on_done(done_task: asyncio.Task) -> None:
            if done_task is self._task:
                self._task = None
            # Retrieve exceptions so cancellation/races do not produce an
            # "exception was never retrieved" warning in the qasync loop.
            with contextlib.suppress(asyncio.CancelledError, Exception):
                done_task.result()

        task.add_done_callback(on_done)

    def _cancel_task(self) -> None:
        if self._task is not None and not self._task.done():
            self._task.cancel()
        self._task = None

    def _default_depth_idx(self) -> int:
        bpp = getattr(self._config.settings.builtin, "vnc_default_depth", None)
        try:
            bpp = int(bpp)
        except (TypeError, ValueError):
            return _DEFAULT_DEPTH_IDX
        for idx, preset in enumerate(_DEPTH_PRESETS):
            if preset.bpp == bpp:
                return idx
        return _DEFAULT_DEPTH_IDX

    # ── Depth selection ───────────────────────────────────────────────────

    def _on_depth_clicked(self, idx: int) -> None:
        _depth_preset(idx)
        if idx == self._depth_idx:
            return

        self._depth_idx = idx
        self._vnc.set_depth(idx)
        self._update_depth_buttons()
        preset = _depth_preset(idx)
        logger.info("[VNC] depth changed to %s for %s", preset.label, self._ip)
        self._audit("vnc_depth_change")

    def _update_depth_buttons(self) -> None:
        for idx, button in enumerate(self._depth_btns):
            button.setStyleSheet(
                _SS_BTN_ACTIVE if idx == self._depth_idx else _SS_BTN_NORMAL
            )

    # ── Public API ────────────────────────────────────────────────────────

    def set_session(self, session: CashSession | None) -> None:
        self._session = session

    def set_process_sink(
        self, sink: Callable[[str, subprocess.Popen], None] | None
    ) -> None:
        """Приёмник внешнего VNC-клиента: (ip, процесс) → учтён в менеджере сессий."""
        self._process_sink = sink

    @property
    def state(self) -> str:
        if self._vnc.is_connected:
            return "connected"
        if self._vnc.conn_state == _ConnState.CONNECTING:
            return "connecting"
        if self._vnc.conn_state == _ConnState.ERROR:
            return "error"
        return "idle"

    def connect_vnc(self) -> None:
        self._spawn_task(self._connect_flow())

    def disconnect_vnc(self) -> None:
        # A pending _connect_flow sleep must not reconnect after an explicit
        # disconnect button click.
        self._cancel_task()
        self._sync_embedded_ip()
        self._vnc.disconnect_vnc()
        self._audit("vnc_disconnect")

    def open_client(self, fullscreen: bool) -> None:
        """Open VNC via the available client.

        The external vncviewer is used only when a client path is explicitly
        configured and the executable exists; otherwise the built-in viewer
        opens in a separate window (fullscreen on request).
        """
        exe_str = (self._config.settings.programs.vnc_client_path or "").strip()
        exe = Path(exe_str).expanduser() if exe_str else None
        if exe is not None and exe.is_file():
            logger.info("[VNC] external client %r → open external", str(exe))
            self._spawn_task(self._open_fullscreen_async(exe))
            return
        logger.info("[VNC] no external client → built-in viewer window")
        win = self._open_client_window()
        self._spawn_task(self._connect_client_window(win, fullscreen))

    def open_fullscreen(self) -> None:
        self.open_client(fullscreen=True)

    def _open_client_window(self) -> VncClientWindow:
        if self._client_window is None:
            win = VncClientWindow(self._ip, depth_idx=self._depth_idx,
                                  port=self._viewer_port)
            # Страховка от GC: превью может умереть раньше окна (закрытие
            # вкладки при открытом просмотре), и без сильной ссылки окно
            # вспыхнет и исчезнет.
            _HELD_WINDOWS.append(win)

            def _forget() -> None:
                # При teardown процесса реестр мог быть уже очищен —
                # удаление не должно ронять интерпретатор.
                with contextlib.suppress(ValueError):
                    _HELD_WINDOWS.remove(win)

            win.destroyed.connect(_forget)
            win.viewer.set_depth(self._depth_idx)
            win.viewer.state_changed.connect(self._on_vnc_state)
            self._client_window = win
        else:
            win = self._client_window
        # The window is created lazily; keep it in sync if the tab IP changes.
        win.update_ip(self._ip)
        win.viewer._ip = self._ip
        return win

    async def _connect_client_window(
        self, win: VncClientWindow, fullscreen: bool
    ) -> None:
        win.show_client(fullscreen)
        if win.viewer.is_connected:
            return
        # Требование: сперва сервер на кассе, потом подключение клиента.
        started, reason = await self._ensure_x11vnc()
        if not started:
            self.state_changed.emit("error", self._x11vnc_error(reason))
            return
        if not self._vnc.is_connected:
            await asyncio.sleep(_VNC_START_DELAY)
        win.viewer.connect_vnc()

    @property
    def _viewer_port(self) -> int:
        """Порт, по которому подключается встроенный просмотр.

        Берётся у самого просмотра, потому что он уже разрешил настройки в
        одно число при создании. Всё, что поднимает сервер или клиента,
        обязано спрашивать порт здесь, иначе значения снова разъедутся.
        """
        port = getattr(self._vnc, "_port", None)
        if port:
            return int(port)
        return _configured_vnc_port()

    async def _port_listening(self) -> bool:
        """Слушает ли касса порт VNC. Только для ожидания готовности."""
        port = self._viewer_port
        try:
            result = await self._session.ssh.execute(
                f"netstat -ltn 2>/dev/null | grep -q ':{port} '", timeout=5
            )
        except Exception:
            return False
        return bool(getattr(result, "success", False))

    async def _ensure_x11vnc(self) -> tuple[bool, str]:
        """Общий старт для всех кнопок VNC.

        Единственная точка запуска сервера, её зовут все входы: кнопка в
        тулбаре, полноэкранный режим, подключение встроенного просмотра.

        Команда начинается с ``killall x11vnc``, то есть это перезапуск, и
        несёт ``-nopw`` — сервер без пароля. Проверять «может, уже запущен»
        по одному факту прослушивания порта нельзя: если x11vnc на кассе
        поднят кем-то с паролем, порт слушает, и внешний клиент подключался
        именно к нему и спрашивал пароль. Встроенный просмотр пароль не
        спрашивает, из-за чего выглядело так, будто сервер не запустился.

        Поэтому проверка идёт по живой сессии, а не по порту. Раз сессия
        встроенного просмотра установлена, сервер на кассе наш и пароля не
        спрашивает — перезапускать его нельзя, активная картинка оборвётся.
        Внешний клиент к тому же серверу подключается штатно: x11vnc запущен
        с ``-shared``, то есть клиентов несколько.
        """
        if not self._session or not self._session.is_connected:
            return False, "нет подключения к кассе"
        if self._vnc.is_connected:
            logger.info("[VNC] встроенный просмотр уже в сессии, x11vnc не трогаем")
            return True, ""
        try:
            result = await self._session.ssh.execute(
                _x11vnc_cmd(self._viewer_port), timeout=10
            )
        except Exception as exc:
            logger.error("[VNC] x11vnc failed: %s", exc)
            return False, str(exc) or type(exc).__name__

        if not getattr(result, "success", False):
            detail = (getattr(result, "stderr", "") or "").strip()[:120]
            code = getattr(result, "exit_code", "?")
            logger.error("[VNC] x11vnc вернул ошибку: %s (код %s)", detail, code)
            return False, detail or f"x11vnc вернул код {code}"

        # Подождать, пока сервер начнёт слушать: клиент, запущенный сразу,
        # не подключится.
        step = 0.5
        waited = 0.0
        while waited < _SERVER_READY_TIMEOUT:
            await asyncio.sleep(step)
            waited += step
            if await self._port_listening():
                return True, ""
        return False, "сервер не начал слушать порт"

    @staticmethod
    def _x11vnc_error(reason: str) -> str:
        return f"⚠  Не удалось запустить x11vnc на кассе: {reason}" if reason else (
            "⚠  Не удалось запустить x11vnc на кассе"
        )

    async def _open_fullscreen_async(self, exe: Path) -> None:
        # Требование: сперва сервер на кассе, потом клиент.
        started, reason = await self._ensure_x11vnc()
        if not started:
            # Запускать просмотрщик без работающего x11vnc бессмысленно: он
            # откроется и молча не подключится. Пользователь должен знать
            # почему.
            self.state_changed.emit("error", self._x11vnc_error(reason))
            return
        if not self._vnc.is_connected:
            await asyncio.sleep(_VNC_START_DELAY)

        # Порт тот же, что и у встроенного просмотра: внешний клиент должен
        # видеть ту же картинку, а не подключаться к соседнему порту.
        port = self._viewer_port
        vnc_config = self._config.settings.vnc_preview
        args = [
            str(exe),
            f"{self._ip}:{port}",
            f"-Quality={vnc_config.quality}",
            f"-ColorLevel={vnc_config.color_level}",
        ]
        try:
            proc = subprocess.Popen(args)
            if self._process_sink is not None:
                self._process_sink(self._ip, proc)
            self._audit("vnc_fullscreen")
        except Exception as exc:
            logger.error("[VNC] fullscreen error: %s", exc)
            self.state_changed.emit("error", f"⚠  Не удалось открыть VNC клиент: {exc}")

    async def _connect_flow(self) -> None:
        # Требование: сперва сервер на кассе, потом подключение просмотра.
        started, reason = await self._ensure_x11vnc()
        if not started:
            self.state_changed.emit("error", self._x11vnc_error(reason))
            return
        if started:
            self.state_changed.emit(
                "connecting", f"⏳  Подключение к {self._ip}…"
            )
        await asyncio.sleep(_VNC_START_DELAY)
        # ``_ip`` is intentionally writable from the tab owner.  Synchronize
        # it immediately before opening a new socket so an IP switch does not
        # connect the embedded widget to a stale address.
        self._sync_embedded_ip()
        self._vnc.connect_vnc()

    def _sync_embedded_ip(self) -> None:
        self._vnc._ip = self._ip

    def _on_vnc_state(self, state: str, message: str) -> None:
        if state == "connected":
            logger.info("✅ Открыт VNC-просмотр для кассы %s", self._ip)
            self._audit("vnc_connect")
        elif state == "error":
            logger.error("[VNC] error on %s: %s", self._ip, message)
        self.state_changed.emit(state, message)

    def _audit(self, action_name: str) -> None:
        # A logging backend outage must not break a terminal-control action.
        try:
            audit_log(
                action_type="tool",
                action_name=action_name,
                target=self._ip,
                result="success",
            )
        except Exception as exc:
            logger.warning("[VNC] audit log failed for %s: %s", action_name, exc)

    def cleanup(self) -> None:
        self._cancel_task()
        self._vnc.cleanup()
        if self._client_window is not None:
            self._client_window.viewer.cleanup()

