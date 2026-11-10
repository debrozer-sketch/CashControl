"""Реестр обработчика подтверждения ключа и сборка данных для диалога.

Ядро не знает про Qt, поэтому GUI отдаёт async-обработчик через
``hostkey_confirm.set_handler``. Проверяем, что реестр глобальный и
чистится, а ``build_info`` отдаёт честные данные ключа: алгоритм,
размер и fingerprint в формате OpenSSH (``SHA256:...``) — именно его
печатает ``ssh-keygen -l``, по нему пользователь сверяет сервер.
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


def test_build_info_ed25519():
    import asyncssh

    key = asyncssh.generate_private_key("ssh-ed25519")
    info = hostkey_confirm.build_info(key, "10.0.0.9", 2222)
    assert info.host == "10.0.0.9"
    assert info.port == 2222
    assert info.algorithm == "ssh-ed25519"
    assert info.bits == 256
    assert info.fingerprint.startswith("SHA256:")
    assert "=" not in info.fingerprint


def test_build_info_rsa_bits_from_pyca():
    """У RSA размер берётся из pyca-ключа, а не выдумывается."""
    import asyncssh

    key = asyncssh.generate_private_key("ssh-rsa", key_size=2048)
    info = hostkey_confirm.build_info(key, "10.0.0.9", 22)
    assert info.algorithm == "ssh-rsa"
    assert info.bits == 2048


def test_build_info_ecdsa_bits_from_curve():
    import asyncssh

    key = asyncssh.generate_private_key("ecdsa-sha2-nistp256")
    info = hostkey_confirm.build_info(key, "10.0.0.9", 22)
    assert info.algorithm == "ecdsa-sha2-nistp256"
    assert info.bits == 256


def test_fingerprint_matches_public_data():
    """Fingerprint считается от того же блоба, что уходит в known_hosts.

    Иначе пользователь сверит отпечаток из диалога, а доверится другому
    ключу.
    """
    import base64
    import hashlib

    import asyncssh

    key = asyncssh.generate_private_key("ssh-ed25519")
    info = hostkey_confirm.build_info(key, "10.0.0.9", 22)
    blob = base64.b64decode(key.export_public_key().split()[1])
    expected = (
        "SHA256:" + base64.b64encode(hashlib.sha256(blob).digest()).decode().rstrip("=")
    )
    assert info.fingerprint == expected
