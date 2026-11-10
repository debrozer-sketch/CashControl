"""VNC-воркер на Rust-ядре: RFB-протокол и конвертация в cashcore.

Класс сохраняет контракт старого (socket-)воркера: поток + очередь
команд + словарь колбэков. Вся сокетная логика, декодирование и
кадровый буфер — в ядре (native/core), сюда остаётся только
перекладывание событий в GUI-колбэки.
"""

from __future__ import annotations

import contextlib
import logging
import queue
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
from cashcontrol.core.native.vnc import VncSession

if TYPE_CHECKING:
    from collections.abc import Callable

logger = logging.getLogger("cashcontrol.builtin.vnc.worker")

# idx пресета _DEPTH_PRESETS -> имя глубины моста
_DEPTH_TO_BRIDGE = {0: "bpp8", 1: "bpp16", 2: "bpp32"}


class _VNCWorker(threading.Thread):
    """RFB-клиент на cashcore: события ядра -> колбэки GUI.

    Смена глубины сериализуется ядром (применяется на границе кадра),
    поэтому старая логика pending_depth/update_outstanding здесь не нужна.
    """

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

        self._session: VncSession | None = None
        self._stop_event = threading.Event()

        self.fb_w = 0
        self.fb_h = 0

    # ── lifecycle ─────────────────────────────────────────────────────────

    def stop(self) -> None:
        """Ask the thread to stop and drop the core session."""
        self._stop_event.set()
        session = self._session
        if session is not None:
            with contextlib.suppress(Exception):
                session.close()

    def run(self) -> None:
        session: VncSession | None = None
        try:
            self._raise_if_stopped()
            session = VncSession()
            self._session = session
            session.start(
                self.host, self.port, _DEPTH_TO_BRIDGE[self._depth_idx]
            )
            self._event_loop(session)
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
            if session is not None:
                with contextlib.suppress(Exception):
                    session.close()
                self._session = None
            self._cb("on_disconnected")

    def _event_loop(self, session: VncSession) -> None:
        session_dead = False
        while not self._stop_event.is_set():
            if not session_dead:
                session_dead = not self._drain_queue(session)
            if self._stop_event.is_set():
                break
            event = session.poll()
            if event is None:
                time.sleep(0.005)
                continue
            kind = event["type"]
            if kind == "connected":
                self.fb_w = int(event["width"])
                self.fb_h = int(event["height"])
                # GUI аллоцирует QImage только после этого события; порядок
                # очереди гарантирует, что оно раньше любого кадра.
                self._cb("on_connected", self.fb_w, self.fb_h)
            elif kind == "frame":
                for patch in event["patches"]:
                    self._cb(
                        "on_frame_update",
                        patch["x"],
                        patch["y"],
                        patch["width"],
                        patch["height"],
                        bytes(patch["rgba"]),
                    )
            elif kind == "resized":
                self.fb_w = int(event["width"])
                self.fb_h = int(event["height"])
                self._cb("on_desktop_resize", self.fb_w, self.fb_h)
            elif kind == "bell":
                self._cb("on_bell")
            elif kind == "closed":
                break
            elif kind == "error":
                raise _VNCError(str(event.get("message", "ошибка VNC")))
            if session_dead and kind not in ("frame",):
                # Актёр уже завершился: досматриваем события до
                # closed/error — реальная причина всплывает через poll,
                # а не глотается race'ом на отправке ввода.
                while True:
                    tail = session.poll()
                    if tail is None:
                        return
                    if tail["type"] == "error":
                        raise _VNCError(
                            str(tail.get("message", "ошибка VNC"))
                        )
                    if tail["type"] == "closed":
                        return

    def _drain_queue(self, session: VncSession) -> bool:
        """Send queued input, coalescing only mouse-move commands.

        Press/release/wheel events retain their order.  Coalescing movement
        prevents a long drag on a slow connection from building an unbounded
        latency queue.

        Возвращает False, если сессия уже завершилась (ввод не уходит).
        """
        latest_motion: tuple | None = None

        def flush_motion() -> bool:
            nonlocal latest_motion
            if latest_motion is not None:
                if not self._send_pointer(
                    session,
                    int(latest_motion[1]),
                    int(latest_motion[2]),
                    int(latest_motion[3]),
                ):
                    return False
                latest_motion = None
            return True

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
                return False

            if command_type == _Cmd.POINTER_EVENT:
                # Fifth item is private metadata: True means a pure move.
                is_motion = len(cmd) > 4 and bool(cmd[4])
                if is_motion:
                    latest_motion = cmd
                    continue
                if not flush_motion():
                    return False
                if not self._send_pointer(session, int(cmd[1]), int(cmd[2]), int(cmd[3])):
                    return False
                continue

            if not flush_motion():
                return False
            try:
                if command_type == _Cmd.KEY_EVENT:
                    session.send_key(int(cmd[2]), bool(cmd[1]))
                elif command_type == _Cmd.FULL_UPDATE:
                    # Ядро запрашивает полный кадр само при смене глубины;
                    # отдельный full-update GUI-командой не нужен.
                    pass
                elif command_type == _Cmd.SET_DEPTH:
                    self._depth_idx = int(cmd[1])
                    _depth_preset(self._depth_idx)  # validate command data
                    session.set_depth(_DEPTH_TO_BRIDGE[self._depth_idx])
            except ValueError:
                # Актёр завершён — реальная причина придёт событием из poll.
                return False

        return flush_motion()

    @staticmethod
    def _send_pointer(session: VncSession, x: int, y: int, mask: int) -> bool:
        """False, если сессия завершилась (ошибка актёра придёт из poll)."""
        try:
            # Координаты ограничивает ядро; отрицательные значения не приходят.
            session.send_pointer(max(0, x), max(0, y), mask & 0xFF)
        except ValueError:
            return False
        return True

    def _raise_if_stopped(self) -> None:
        if self._stop_event.is_set():
            raise _WorkerStoppedError

    def _cb(self, name: str, *args: object) -> None:
        callback = self._cbs.get(name)
        if callback is not None:
            with contextlib.suppress(Exception):
                callback(*args)
