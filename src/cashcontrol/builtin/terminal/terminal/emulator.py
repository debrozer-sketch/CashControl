"""Эмуляция терминала: ядро (cashcore.Vt100) + мышь + scrollback.

Кусочек 11: парсер и экраны переехали в Rust-ядро (cc_vt100, порт
pyte 0.8.2 с golden-паритетом). Питон оставил себе тонкий слой:
приватные режимы (мышь/DECCKM/bracketed paste), кодирование мыши,
paste, колбэки наружу. Не зависит от Qt.

Формат ячеек: namedtuple Char с полями pyte.Char (data, fg, bg, bold,
italics, underscore, strikethrough, reverse, blink) — рендер не менялся.
"""

from __future__ import annotations

import logging
from collections import namedtuple
from collections.abc import Callable
from dataclasses import dataclass

from cashcontrol.core.native import cashcore

_LOG = logging.getLogger("ssh_term.terminal.emulator")

_SCROLLBACK_DEFAULT = 5000

# Поля совпадают с pyte.Char (pyte снят из dist, формат ячеек сохранён).
Char = namedtuple(
    "Char",
    ("data", "fg", "bg", "bold", "italics", "underscore",
     "strikethrough", "reverse", "blink"),
)
Char.__new__.__defaults__ = ("default", "default", False, False, False,
                             False, False, False)

# стандартные 16 цветов (индекс -> hex), чтобы рендер не зависел от имён ядра
_BASE16 = (
    "000000", "800000", "008000", "808000", "000080", "800080", "008080", "c0c0c0",
    "808080", "ff0000", "00ff00", "ffff00", "0000ff", "ff00ff", "00ffff", "ffffff",
)


def color_to_hex(color: str, palette: tuple[str, ...] = _BASE16) -> str | None:
    """fg/bg из Char -> '#rrggbb'. None = системный (default)."""
    if color == "default":
        return None
    if color.startswith("bright"):
        base = color[len("bright"):]
        idx_map = {
            "black": 8, "red": 9, "green": 10, "brown": 11, "yellow": 11,
            "blue": 12, "magenta": 13, "cyan": 14, "white": 15, "gray": 8,
        }
        i = idx_map.get(base)
        return "#" + palette[i] if i is not None else None
    idx_map = {
        "black": 0, "red": 1, "green": 2, "brown": 3, "yellow": 3, "blue": 4,
        "magenta": 5, "cyan": 6, "white": 7, "gray": 8, "silver": 7,
    }
    i = idx_map.get(color)
    if i is not None:
        return "#" + palette[i]
    if len(color) == 6 and all(ch in "0123456789abcdef" for ch in color):
        return "#" + color
    return None


@dataclass(frozen=True)
class MouseEvent:
    """Событие мыши для передачи удалённому приложению."""

    button: int  # 0=left 1=middle 2=right; 64=wheel-up 65=wheel-down
    x: int  # 0-based колонка
    y: int  # 0-based строка (экрана, не scrollback)
    action: str  # "press" | "drag" | "release"


class _ScrollbackView:
    """Тонкая обёртка над scrollback ядра: только len() — рендер
    пользуется исключительно длиной, содержимое берёт через line_at."""

    def __init__(self, vt: object) -> None:
        self._vt = vt

    def __len__(self) -> int:
        return self._vt.total_lines() - self._vt.rows


class TerminalEmulator:
    """VT100/xterm-256color эмулятор с scrollback, мышью и alt-screen.

    Внутри — kernel-Vt100 (Rust). Питон ведёт свои режимы (мышь,
    DECCKM, bracketed paste, keypad) по событиям, которые ядро
    отдаёт после каждого feed.
    """

    def __init__(
        self,
        cols: int = 80,
        rows: int = 24,
        scrollback_lines: int = _SCROLLBACK_DEFAULT,
        on_title: Callable[[str], None] | None = None,
        on_bell: Callable[[], None] | None = None,
        on_write_process: Callable[[str], None] | None = None,
    ) -> None:
        self.cols = cols
        self.rows = rows
        self._vt = cashcore.Vt100(cols, rows, scrollback_lines)

        self._on_title = on_title
        self._on_bell = on_bell
        self._on_write_process = on_write_process

        # режимы, которые ядро не ведёт сам (только репортит событиями)
        self.application_cursor_keys = False  # DECCKM
        self.bracketed_paste = False  # DECSET 2004
        self.mouse_mode = 0  # 0=off 9=X10 1000=click 1002=click+drag 1003=all
        self.mouse_encoding = "x11"  # x11 | utf8 | sgr | urxvt
        self._mouse_pressed = False  # для X10-протокола
        self.application_keypad = False

        self.scroll_offset = 0  # 0 = живой экран; >0 = назад в историю

    # ==================== ПРИЁМ ДАННЫХ ====================

    def feed(self, text: str) -> None:
        """Скормить вывод удалённой стороны. Ядро не падает на битых
        последовательностях; события (title/bell/DA-ответы/режимы)
        разбираются здесь и раздаются колбэкам."""
        try:
            self._vt.feed(text)
        except Exception:
            _LOG.exception("kernel feed failed on chunk (%d chars)", len(text))
            return
        for kind, payload in self._vt.drain_events():
            self._dispatch(kind, payload)
        # scroll_offset держится в ядре: синхронизируем зеркало для рендера
        self.scroll_offset = self._vt.scroll_offset

    def _dispatch(self, kind: str, payload: str) -> None:
        if kind == "title":
            if self._on_title is not None:
                self._on_title(payload)
        elif kind == "bell":
            if self._on_bell is not None:
                self._on_bell()
        elif kind == "write":
            if self._on_write_process is not None:
                self._on_write_process(payload)
        elif kind == "keypad":
            self.application_keypad = payload == "1"
        elif kind == "mode":
            mode_raw, _, flag_raw = payload.partition(":")
            self._handle_private_mode(int(mode_raw), flag_raw == "1")

    def _handle_private_mode(self, mode: int, enable: bool) -> None:
        if mode == 1:
            self.application_cursor_keys = enable
        elif mode == 2004:
            self.bracketed_paste = enable
        elif mode in (9, 1000, 1002, 1003):
            self.mouse_mode = mode if enable else 0
            if not enable:
                self._mouse_pressed = False
        elif mode == 1005:
            self.mouse_encoding = "utf8" if enable else "x11"
        elif mode == 1006:
            self.mouse_encoding = "sgr" if enable else "x11"
        elif mode == 1015:
            self.mouse_encoding = "urxvt" if enable else "x11"
        # 1049/1047/47 (alt screen), 25, 7, 6 — ядро ведёт само

    # ==================== РАЗМЕР ====================

    def resize(self, rows: int, cols: int) -> None:
        if rows == self.rows and cols == self.cols:
            return
        self.rows, self.cols = rows, cols
        self._vt.resize(rows, cols)
        self.scroll_offset = self._vt.scroll_offset

    # ==================== РЕНДЕРУ ====================

    def line_at(self, index: int) -> list[Char] | None:
        """Строка экрана. В alt-режиме index = строка экрана (0..rows-1),
        иначе — глобальная: [scrollback ... | primary]. None — за пределами."""
        if index < 0:
            return None
        line = self._vt.line_at(index)
        if line is None:
            return None
        return [Char(*cell) for cell in line]

    def total_lines(self) -> int:
        return self._vt.total_lines()

    def cursor_xy(self) -> tuple[int, int]:
        return self._vt.cursor()

    def is_cursor_visible(self) -> bool:
        return not self._vt.cursor_hidden()

    @property
    def in_alternate(self) -> bool:
        return self._vt.in_alternate()

    @property
    def scrollback(self) -> _ScrollbackView:
        """len()-совместимое представление scrollback для рендера
        (раньше это был pyte-deque; ядро хранит строки у себя)."""
        return _ScrollbackView(self._vt)

    # ==================== SCROLLBACK ====================

    def scroll_view(self, delta: int) -> None:
        """Прокрутка viewport: положительное = к живому экрану."""
        self._vt.scroll_view(delta)
        self.scroll_offset = self._vt.scroll_offset

    def scroll_to(self, offset: int) -> None:
        self._vt.scroll_to(offset)
        self.scroll_offset = self._vt.scroll_offset

    # ==================== МЫШЬ ====================

    def mouse_bytes(self, ev: MouseEvent) -> str | None:
        """Событие мыши -> escape-строка для хоста. None = не отправлять."""
        mode = self.mouse_mode
        if mode == 0:
            return None
        enc = self.mouse_encoding

        if enc == "sgr":
            act = "m" if ev.action == "release" else "M"
            btn = ev.button if ev.action != "release" else 3
            return f"\x1b[<{btn};{ev.x + 1};{ev.y + 1}{act}"

        if mode == 9 and ev.action != "press":
            return None
        if ev.action == "release" and mode != 1003:
            if mode in (1000, 1002) and enc in ("x11", "utf8", "urxvt"):
                return None
        btn = ev.button
        cb = 32 + btn

        if enc == "utf8":
            return "\x1b[M" + chr(cb) + chr(ev.x + 33) + chr(ev.y + 33)

        if enc == "urxvt":
            return f"\x1b[{btn + 32};{ev.x + 1};{ev.y + 1}M"

        if ev.x + 33 > 255 or ev.y + 33 > 255:
            return None
        return "\x1b[M" + chr(cb) + chr(ev.x + 33) + chr(ev.y + 33)

    # ==================== КЛАВИАТУРА -> ХОСТУ ====================

    def key_bytes(self, text: str) -> str:
        """Обычный текст (в т.ч. Ctrl+буква) — напрямую."""
        return text

    # ==================== ВСТАВКА ====================

    def wrap_paste(self, text: str) -> str:
        """Оформить вставку с учётом bracketed paste mode."""
        if self.bracketed_paste:
            return "\x1b[200~" + text + "\x1b[201~"
        return text

    # ==================== ОЧИСТКА ====================

    def clear_scrollback(self) -> None:
        self._vt.clear_scrollback()
        self.scroll_offset = 0

    def reset(self) -> None:
        """Полный сброс эмулятора (RIS)."""
        self._vt.reset()
        self.scroll_offset = 0
        self.application_keypad = False
        self.application_cursor_keys = False
        self.bracketed_paste = False
        self.mouse_mode = 0
        self._mouse_pressed = False
