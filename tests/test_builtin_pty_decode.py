"""Декодирование PTY уехало в ядро (срез 3б): контракт адаптера.

Utf-8-хвост с межчанковым разрывом и fallback cp1251 живёт в
cc-ssh::pty_decoder (юнит-тесты native/ssh/tests/pty_decoder_tests.rs).
Python-адаптер обязан отдавать текст ядра в эмулятор как есть — без
собственного декодера и состояния разрыва.
"""

from __future__ import annotations

import sys

import pytest

from cashcontrol.builtin.ssh_terminal_launcher import builtin_terminal_root

pytestmark = pytest.mark.skipif(
    not builtin_terminal_root().is_dir(),
    reason="vendored builtin/terminal is not present",
)


@pytest.fixture(scope="module")
def pty_module():
    root = builtin_terminal_root()
    if str(root) not in sys.path:
        sys.path.insert(0, str(root))
    import core.pty as pty_mod

    return pty_mod


def test_stream_has_no_own_decoder(pty_module):
    stream = pty_module.PtyStream(conn=None)
    assert not hasattr(stream, "_decode")
    assert not hasattr(stream, "_partial_utf8")


def test_output_event_reaches_emulator_untouched(pty_module):
    # текст из pty_data уже декодирован ядром (включая cp1251-fallback)
    outputs: list[str] = []
    stream = pty_module.PtyStream(conn=None, on_output=outputs.append)
    stream._emit_output("Привет")
    stream._emit_output("x" * (4096 + 1))  # большой чанк — порции, без перекодировки
    assert outputs[0] == "Привет"
    assert "".join(outputs[1:]) == "x" * (4096 + 1)
