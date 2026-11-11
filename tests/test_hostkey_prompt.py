"""Реестр обработчика подтверждения ключа.

Ядро не знает про Qt, поэтому GUI отдаёт async-обработчик через
``hostkey_confirm.set_handler``. Проверяем, что реестр глобальный и
чистится. Данные ключа (алгоритм, размер, fingerprint) собирает ядро
в handshake — проверено Rust-тестами known_hosts/session (кусочек 3а);
build_info asyncssh снят вместе с asyncssh-клиентом (кусочек 8).
"""

from __future__ import annotations

import pytest

from cashcontrol.core import hostkey_confirm


@pytest.fixture(autouse=True)
def _clean_handler():
    hostkey_confirm.set_handler(None)
    yield
    hostkey_confirm.set_handler(None)


async def test_handler_registry_roundtrip():
    calls: list = []

    async def handler(info):
        calls.append(info)
        return True

    hostkey_confirm.set_handler(handler)
    assert hostkey_confirm.get_handler() is handler
    hostkey_confirm.set_handler(None)
    assert hostkey_confirm.get_handler() is None


def test_hostkey_info_is_plain_data():
    """Диалогу хватает плоских полей: их собирает ядро в handshake."""
    info = hostkey_confirm.HostKeyInfo(
        host="10.0.0.9", port=2222, algorithm="ssh-ed25519",
        bits=256, fingerprint="SHA256:AAAA",
    )
    assert info.host == "10.0.0.9" and info.port == 2222
    assert info.algorithm == "ssh-ed25519" and info.bits == 256
    assert info.fingerprint.startswith("SHA256:")
