"""Генератор golden-векторов для куска 11: сценарии байт → буфер pyte.

Запуск: .venv\\Scripts\\python.exe scripts\\gen_vt100_vectors.py
Результат: native\\vt100\\tests\\vectors.json (коммитится в репо).
"""

from __future__ import annotations

import json
from pathlib import Path

import pyte


def cells(screen: pyte.Screen) -> list[list[list]]:
    """Буфер в виде 9-кортежей (порядок полей pyte.Char)."""
    out = []
    for y in range(screen.lines):
        line = screen.buffer[y]
        row = []
        for x in range(screen.columns):
            c = line[x]
            row.append([c.data, c.fg, c.bg, c.bold, c.italics, c.underscore,
                        c.strikethrough, c.reverse, c.blink])
        out.append(row)
    return out


def run(name: str, seq: str, cols: int = 20, rows: int = 6) -> dict:
    screen = pyte.Screen(cols, rows)
    stream = pyte.Stream(screen)
    stream.feed(seq)
    return {
        "name": name, "seq": seq, "cols": cols, "rows": rows,
        "cursor": [screen.cursor.x, screen.cursor.y],
        "cursor_hidden": screen.cursor.hidden,
        "cells": cells(screen),
    }


SCENARIOS = [
    ("plain_text", "hello world"),
    ("crlf", "line one\r\nline two\r\n\r\nline four"),
    ("tabs", "a\tb\tc"),
    ("sgr_colors", "\x1b[1;31mred bold\x1b[0m plain \x1b[38;5;196mc256\x1b[48;2;10;20;30mbg\x1b[0m"),
    ("sgr_256_chain", "\x1b[38;5;46;48;5;17mX\x1b[mY"),
    ("erase_line", "abcdef\x1b[1;3H\x1b[Ktail"),
    ("erase_display", "aaaa\r\nbbbb\r\ncccc\x1b[2;1H\x1b[0Jafter"),
    ("erase_display_1", "aaaa\r\nbbbb\r\ncccc\x1b[2;2H\x1b[1J"),
    ("insert_chars", "abcdef\x1b[1;2H\x1b[3@XX"),
    ("delete_chars", "abcdef\x1b[1;2H\x1b[2P"),
    ("erase_chars", "abcdef\x1b[1;2H\x1b[2X"),
    ("insert_lines", "L1\r\nL2\r\nL3\x1b[2;1H\x1b[1L"),
    ("delete_lines", "L1\r\nL2\r\nL3\r\nL4\x1b[2;1H\x1b[1M"),
    ("margins_scroll", "A1\r\nA2\r\nA3\r\nA4\r\nA5\x1b[2;4r\x1b[4;1H\n\n\nX"),
    ("margins_reverse", "A1\r\nA2\r\nA3\x1b[1;3r\x1b[1;1H\x1bM"),
    ("cursor_moves", "\x1b[3;4Hx\x1b[2Ay\x1b[1Cz\x1b[2Dw"),
    ("cursor_column_line", "\x1b[5Gc\x1b[3dL"),
    ("alt_screen_cycle", "main\x1b[?1049h\x1b[2J\x1b[Halt-screen!\x1b[?1049l"),
    ("decawm_wrap", "012345678901234567890123456789", 10, 4),
    ("decawm_off", "\x1b[?7l0123456789ABC", 10, 4),
    ("combining", "e\u0301x a\u030a"),
    ("wide_chars", "\u4f60\u597d\u4e16\u754c"),
    ("dsr_cursor", "\x1b[4;5H\x1b[6n"),
    ("da_primary", "\x1b[c"),
    ("tab_stops", "\x1b[3Ga\x1b[H\tX"),
    ("decsc_decrc", "abc\x1b7def\x1b8X"),
    ("decaln", "\x1b#8"),
    ("osc_title", "\x1b]0;my title\x07tail"),
    ("bell_ignored", "a\ab"),
    ("del_nul_ignored", "a\x00\x7fb"),
    ("can_in_csi", "ab\x1b[3\x18cd"),
    ("scroll_up_index", "L1\r\nL2\r\nL3\r\nL4\r\nL5\r\nL6\n"),
    ("reverse_index_top", "L1\r\nL2\x1b[H\x1bM"),
    ("ri_at_bottom_margin", "\x1b[2;3r\x1b[2;1H\x1bM"),
    ("sgr_reset_all", "\x1b[1;4;31mX\x1b[0mY\x1b[mZ"),
    ("vpa_no_bounds_escape", "\x1b[99dX", 20, 4),
    ("unknown_csi_noop", "ok\x1b[?9999z!"),
]

vectors = [
    run(t[0], t[1], cols=(t[2] if len(t) > 2 else 20), rows=(t[3] if len(t) > 3 else 6))
    for t in SCENARIOS
]

out = Path(__file__).resolve().parent.parent / "native" / "vt100" / "tests" / "vectors.json"
out.write_text(json.dumps(vectors, ensure_ascii=False), encoding="utf-8")
print(f"{len(vectors)} vectors -> {out}")
