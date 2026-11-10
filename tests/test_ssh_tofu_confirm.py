"""Врата TOFU моста: подтверждение ключа управляется настройкой.

Кусок 3а: порядок «ключ до пароля» гарантируется протоколом SSH и
ядром (handshake вызывает check_server_key до аутентификации —
Rust-тесты крейта). Здесь — поведение врат Python: настройка,
headless-фолбэк с аудитом, отказ изменённого ключа.
"""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest
from tests._ssh_fakes import install

from cashcontrol.core import hostkey_confirm
from cashcontrol.core import ssh as ssh_mod


def _session(confirm: bool = True, loop: asyncio.AbstractEventLoop | None = None):
    monkeypatch = pytest.MonkeyPatch()
    bridge = install(monkeypatch, ssh_mod)
    s = ssh_mod.SSHSession(host="10.0.0.1")
    s._config = SimpleNamespace(
        settings=SimpleNamespace(
            connection=SimpleNamespace(ssh_confirm_first_key=confirm)
        )
    )
    s._loop = loop
    bridge.connected = False
    return s, bridge, monkeypatch


def test_setting_disabled_trusts_without_dialog() -> None:
    s, _, mp = _session(confirm=False)
    try:
        verdict = s._hostkey_gate("first", None, "ssh-ed25519", 256, "SHA256:abc")
        assert verdict == (True, False)
    finally:
        mp.undo()


def test_no_handler_headless_auto_trusts() -> None:
    s, _, mp = _session(confirm=True)
    try:
        assert hostkey_confirm.get_handler() is None
        verdict = s._hostkey_gate("first", None, "ssh-ed25519", 256, "SHA256:abc")
        assert verdict == (True, False)
    finally:
        mp.undo()


def test_changed_key_is_rejected() -> None:
    """Ключ, расходящийся с known_hosts, без спец-диалога отклоняется."""
    s, _, mp = _session(confirm=True)
    try:
        verdict = s._hostkey_gate(
            "changed", "SHA256:old", "ssh-ed25519", 256, "SHA256:new"
        )
        assert verdict == (False, False)
    finally:
        mp.undo()


def test_dialog_verdict_is_delivered(monkeypatch) -> None:
    """Синхронные врата доставляют решение async-обработчика GUI."""
    s, _, mp = _session(confirm=True)

    async def handler(info):
        assert info.host == "10.0.0.1"
        assert info.fingerprint == "SHA256:abc"
        return False  # пользователь отказал

    hostkey_confirm.set_handler(handler)
    try:
        loop = asyncio.new_event_loop()
        try:
            s._loop = loop

            async def _drive():
                # врата зовутся из worker-потока — эмулируем to_thread
                return await asyncio.to_thread(
                    s._hostkey_gate, "first", None, "ssh-ed25519", 256, "SHA256:abc"
                )

            verdict = loop.run_until_complete(_drive())
        finally:
            loop.close()
        assert verdict == (False, False)
    finally:
        hostkey_confirm.set_handler(None)
        mp.undo()


def test_bridge_receives_gate_callback() -> None:
    """Сессия регистрирует врата в мосте при __init__ (до connect)."""
    s, bridge, mp = _session(confirm=False)
    try:
        assert len(bridge.hostkey_handlers) == 1
        assert bridge.hostkey_handlers[0] == s._hostkey_gate
    finally:
        mp.undo()
