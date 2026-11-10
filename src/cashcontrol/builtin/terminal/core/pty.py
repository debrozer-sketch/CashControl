"""PTY-канал терминала: адаптер ядра cashcore (PtyBridge) -> поток.

Срез 3б: create_process заменён kernel PTY (актёр cc-ssh, russh).
Декодер (utf-8 с межчанковым хвостом, fallback cp1251) живёт в ядре;
здесь — poll-модель QTimer + порционная подача в эмулятор (pyte
медленный: большой чанк режется, между порциями отдаём управление
loop'у, чтобы Qt успевал repaint/ввод).
"""

from __future__ import annotations

import gc
import logging
from typing import Callable, Optional

from PySide6.QtCore import QTimer

_LOG = logging.getLogger("ssh_term.core.pty")

_POLL_MS = 16  # ~60 Гц вычитывания ядра
_FEED_SLICE = 4096

# полный sweep GC по живому scrollback (1.6M+ Char-объектов под большим
# окном) даёт периодические паузы по 50-100 мс на верхушке чанк-фида.
# Эмитатор не создаёт reference-циклов на горячем пути (refcount всё
# освобождает), поэтому мусорный коллектор можно выключать на время флуда
# и разрешать один полный проход после — пауза мажет на конец потока,
# а не в середину прокрутки.
_gc_guard = 0


def _gc_acquire() -> None:
    global _gc_guard
    if _gc_guard == 0:
        gc.disable()
    _gc_guard += 1


def _gc_release() -> None:
    global _gc_guard
    _gc_guard -= 1
    if _gc_guard == 0:
        gc.enable()


class PtyStream:
    """Интерактивная PTY-сессия поверх kernel PtyBridge (poll-модель)."""

    def __init__(
        self,
        conn,  # core.connection.SSHConnection
        rows: int = 24,
        cols: int = 80,
        term_type: str = "xterm-256color",
        on_output: Optional[Callable[[str], None]] = None,
        on_closed: Optional[Callable[[Optional[int]], None]] = None,
    ) -> None:
        self._conn = conn
        self._rows = rows
        self._cols = cols
        self._term_type = term_type
        self._on_output = on_output
        self._on_closed = on_closed

        self._pty = None  # cashcore.PtyBridge после start()
        self._timer: Optional[QTimer] = None
        self._closed_fired = False

    # ---- properties ----

    @property
    def is_running(self) -> bool:
        return self._pty is not None and self._pty.is_alive()

    # ---- public API ----

    def start(self) -> None:
        """Открыть PTY ядра и запустить poll-таймер.

        open_pty — block_on в allow_threads внутри моста (один RTT,
        GIL отпущен): вызов синхронный из qasync-цикла, как решено
        в плане среза (channel open не тянет handshake).
        """
        if self.is_running:
            return
        self._pty = self._conn.open_pty(
            cols=self._cols, rows=self._rows, term_type=self._term_type
        )
        self._timer = QTimer()
        self._timer.timeout.connect(self._poll)
        self._timer.start(_POLL_MS)

    def stop(self) -> None:
        """Закрыть PTY-канал и poll-таймер (без ожидания: close ядра
        синхронный send в инбокс актёра)."""
        if self._timer is not None:
            self._timer.stop()
            self._timer = None
        pty, self._pty = self._pty, None
        if pty is not None:
            pty.close()

    def resize(self, rows: int, cols: int) -> None:
        """Изменить размер PTY (мост ждёт cols, rows; разворот здесь)."""
        self._rows, self._cols = rows, cols
        if self._pty is not None and self._pty.is_alive():
            self._pty.resize(cols, rows)

    def write_sync(self, data: str) -> None:
        """Быстрая запись без drain (для интерактивного ввода из Qt-слоя)."""
        pty = self._pty
        if pty is not None and pty.is_alive():
            pty.write(data.encode("utf-8"))

    # ---- internals ----

    def _poll(self) -> None:
        """Вычитать события ядра: данные — в эмулятор, закрытие — once."""
        pty = self._pty
        if pty is None:
            return
        try:
            while True:
                event = pty.poll()
                if event is None:
                    return
                kind = event["type"]
                if kind == "pty_data":
                    self._emit_output(event["text"])
                elif kind == "pty_closed":
                    if not self._closed_fired:
                        self._closed_fired = True
                        if self._timer is not None:
                            self._timer.stop()
                            self._timer = None
                        if self._on_closed is not None:
                            self._on_closed(event.get("exit_code"))
                    return
        except Exception:  # noqa: BLE001 - мост/канал умер: гасим канал
            _LOG.exception("pty poll failed")
            self._fire_closed(None)

    def _fire_closed(self, exit_code: Optional[int]) -> None:
        if self._closed_fired:
            return
        self._closed_fired = True
        if self._timer is not None:
            self._timer.stop()
            self._timer = None
        if self._on_closed is not None:
            self._on_closed(exit_code)

    def _emit_output(self, text: str) -> None:
        """Порционная подача в эмулятор.

        Большой чанк скармливается emulator.feed синхронно и за один раз
        морозит основной цикл на десятки мс (pyte медленный). Режем на
        _FEED_SLICE и отдаём управление loop'у между порциями, чтобы Qt
        успевал прожимать repaint/ввод — терминал не «виснет», а плавно
        догоняет поток."""
        on_output = self._on_output
        if on_output is None:
            return
        if len(text) <= _FEED_SLICE:
            on_output(text)
            return
        _gc_acquire()
        try:
            # poll синхронный — порции уходят подряд без await: очередь
            # ядра (cap 256) переживает фид, а Qt получает паузы между
            # тиками таймера, а не между порциями одного тика.
            for i in range(0, len(text), _FEED_SLICE):
                on_output(text[i : i + _FEED_SLICE])
        finally:
            _gc_release()
