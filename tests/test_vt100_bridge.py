"""Мост Vt100 (кусочек 11): паритет с pyte в рантайме.

Ядро и pyte получают одни и те же сценарии; сравниваются буферы
(9-кортежи ячеек), курсор и события DA/DSR.
"""

from __future__ import annotations

import pytest

from cashcontrol.core.native import cashcore

pyte = pytest.importorskip("pyte")

from pyte.screens import Char  # noqa: E402

SCENARIOS = [
    "hello world\r\nline two",
    "\x1b[1;31mred bold\x1b[0m plain",
    "\x1b[38;5;46;48;5;17mX\x1b[mY",
    "\x1b[48;2;10;20;30mbg\x1b[0m",
    "abcdef\x1b[1;3H\x1b[Ktail",
    "aaaa\r\nbbbb\r\ncccc\x1b[2;1H\x1b[0Jafter",
    "abcdef\x1b[1;2H\x1b[3@XX",
    "abcdef\x1b[1;2H\x1b[2P",
    "abcdef\x1b[1;2H\x1b[2X",
    "L1\r\nL2\r\nL3\x1b[2;1H\x1b[1L",
    "L1\r\nL2\r\nL3\r\nL4\x1b[2;1H\x1b[1M",
    "A1\r\nA2\r\nA3\r\nA4\r\nA5\x1b[2;4r\x1b[4;1H\n\n\nX",
    "\x1b[3;4Hx\x1b[2Ay\x1b[1Cz\x1b[2Dw",
    "main\x1b[?1049h\x1b[2J\x1b[Halt-screen!\x1b[?1049l",
    "012345678901234567890123456789",
    "e\u0301x a\u030a",
    "\u4f60\u597d\u4e16\u754c",
    "\x1b[4;5H\x1b[6n",
    "\x1b[c",
    "\x1b[3Ga\x1b[H\tX",
    "abc\x1b7def\x1b8X",
    "\x1b]0;my title\x07tail",
    "a\x00\x7fb",
    "ab\x1b[3\x18cd",
    "L1\r\nL2\r\nL3\r\nL4\r\nL5\r\nL6\n",
    "\x1b[?25lhidden\x1b[?25h",
    "\x1b[?1049h\x1b[?47h\x1b[?1047l",
]


def pyte_cells(screen: pyte.Screen) -> list[list[tuple]]:
    out = []
    for y in range(screen.lines):
        line = screen.buffer[y]
        out.append([tuple(line[x]) for x in range(screen.columns)])
    return out


def kernel_cells(vt: cashcore.Vt100) -> list[list[tuple]]:
    """Только активный экран (без scrollback), как pyte.buffer."""
    offset = vt.total_lines() - vt.rows
    out = []
    for y in range(vt.rows):
        line = vt.line_at(offset + y)
        out.append([tuple(cell) for cell in line])
    return out


@pytest.mark.parametrize("seq", SCENARIOS)
def test_kernel_matches_pyte(seq: str) -> None:
    cols, rows = 20, 6
    screen = pyte.Screen(cols, rows)
    pyte.Stream(screen).feed(seq)

    vt = cashcore.Vt100(cols, rows, 5000)
    vt.feed(seq)

    # В alt-режиме python-обёртка сравнивает только экран: kernel
    # line_at(0..rows) в alt отдаёт строки экрана — как pyte.buffer.
    got = kernel_cells(vt)
    want = pyte_cells(screen)
    assert got == want, f"буферы разошлись на {seq!r}"
    assert (vt.cursor()[0], vt.cursor()[1]) == (screen.cursor.x, screen.cursor.y)


def test_da_response_event() -> None:
    vt = cashcore.Vt100(20, 6, 100)
    vt.feed("\x1b[c")
    events = vt.drain_events()
    assert ("write", "\x1b[?6c") in events


def test_dsr_cursor_position() -> None:
    vt = cashcore.Vt100(20, 6, 100)
    vt.feed("\x1b[4;5H\x1b[6n")
    events = vt.drain_events()
    assert ("write", "\x1b[4;5R") in events


def test_title_event() -> None:
    vt = cashcore.Vt100(20, 6, 100)
    vt.feed("\x1b]0;my title\x07x")
    events = vt.drain_events()
    assert ("title", "my title") in events


def test_private_mode_events() -> None:
    vt = cashcore.Vt100(20, 6, 100)
    vt.feed("\x1b[?1049h")
    events = vt.drain_events()
    assert ("mode", "1049:1") in events
    assert vt.in_alternate() is True
    vt.feed("\x1b[?1049l")
    events = vt.drain_events()
    assert ("mode", "1049:0") in events
    assert vt.in_alternate() is False


def test_scrollback_and_total_lines() -> None:
    vt = cashcore.Vt100(10, 3, 100)
    vt.feed("L1\r\nL2\r\nL3\r\nL4\r\nL5\r\nL6")
    # L1..L3 вытеснены экраном в scrollback
    assert vt.total_lines() == vt.rows + 3
    top = vt.line_at(0)
    assert top is not None
    assert "".join(cell[0] for cell in top).strip().startswith("L1")
    live = vt.line_at(3)
    assert live is not None
    assert "".join(cell[0] for cell in live).strip().startswith("L4")


def test_resize_keeps_content() -> None:
    vt = cashcore.Vt100(20, 6, 100)
    vt.feed("hello\r\nworld")
    vt.resize(8, 10)
    assert vt.cols == 10
    line = vt.line_at(0)
    assert line is not None
    assert "".join(cell[0] for cell in line).startswith("hello")


def test_cell_tuple_field_order() -> None:
    """Кортеж совпадает с pyte.Char по составу полей."""
    assert Char._fields == (
        "data", "fg", "bg", "bold", "italics",
        "underscore", "strikethrough", "reverse", "blink",
    )
    vt = cashcore.Vt100(4, 2, 10)
    vt.feed("a")
    cell = tuple(vt.line_at(0)[0])
    assert len(cell) == len(Char._fields)
