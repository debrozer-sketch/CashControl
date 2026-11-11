"""Кусок 9: паритет kernel-fernet с cryptography.fernet в обе стороны."""

import base64
import hashlib

import pytest
from cryptography.fernet import Fernet as PyFernet
from cryptography.fernet import InvalidToken

from cashcontrol.core.native import cashcore


KEY = "_1YZG5x-7qCmdXIx-0TGDtUSUQ5dtsnztqei3JeAmOk="
TOKEN = "gAAAAABq8-A_amjockwl18p30hgkzfmAqwQYDxgrPC7NkmQTu5EL4_SIz6evX6_1ilILSwgnNyvm8sTVSVb64zY-XgHsJ8KTKrEz0Y3_QTGvlFpsWe1_nyI="
PLAIN = "привет касса 123"


def test_kernel_decrypts_python_token():
    assert cashcore.fernet_decrypt(KEY, TOKEN) == PLAIN


def test_python_decrypts_kernel_token():
    token = cashcore.fernet_encrypt(KEY, "пароль 42 🙂")
    assert PyFernet(KEY).decrypt(token.encode()).decode() == "пароль 42 🙂"


def test_roundtrip_kernel():
    token = cashcore.fernet_encrypt(KEY, PLAIN)
    assert cashcore.fernet_decrypt(KEY, token) == PLAIN


def test_kernel_rejects_bad_hmac():
    with pytest.raises(RuntimeError, match="invalid_token"):
        cashcore.fernet_decrypt(KEY, TOKEN[:-3] + "AAA")


def test_kernel_rejects_wrong_key():
    fresh = cashcore.fernet_generate_key()
    with pytest.raises(RuntimeError, match="invalid_token"):
        cashcore.fernet_decrypt(fresh, TOKEN)


def test_generate_key_compatible_with_python():
    key = cashcore.fernet_generate_key()
    f = PyFernet(key.encode())
    token = cashcore.fernet_encrypt(key, "x")
    assert f.decrypt(token.encode()) == b"x"


def test_python_rejects_corrupted_kernel_token():
    token = cashcore.fernet_encrypt(KEY, "secret")
    with pytest.raises(InvalidToken):
        PyFernet(KEY).decrypt((token[:-3] + "AAA").encode())


def test_fingerprint_parity_known_hosts_blob():
    """Fingerprint паритета не касается, но base64-алфавит один:
    urlsafe-алфавит обеих сторон идентичен (санити на алфавит)."""
    token = cashcore.fernet_encrypt(KEY, "abc")
    assert set(token) <= set(
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_="
    )
