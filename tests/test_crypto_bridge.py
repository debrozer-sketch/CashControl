"""Мост cashcore: DPAPI-пара (cc-crypto).

Паритет с ctypes-реализацией _3 (core/security/dpapi.py): описание
«CashControl», дефолт энтропии b"CashControl.keystore.v1", блобы
взаимно читаемы. Кросс-тесты идут субпроцессом с venv _3; при его
отсутствии пропускаются.
"""

from __future__ import annotations

import base64
import os
import subprocess
import sys
from pathlib import Path

import pytest

from cashcontrol.core.native import cashcore

_DEFAULT_ENTROPY = b"CashControl.keystore.v1"

_REPO_ROOT = Path(__file__).resolve().parents[1]
_PY3 = Path(r"D:\Project\CashControl_3\.venv\Scripts\python.exe")

_CROSS_SCRIPT = """
import base64, sys
sys.path.insert(0, r"D:\\Project\\CashControl_3\\src")
from cashcontrol.core.security import dpapi

payload = base64.b64decode(sys.argv[1])
if sys.argv[2] == "seal":
    print(base64.b64encode(dpapi.dpapi_protect(payload, sys.stdin.buffer.read() or None)).decode())
else:
    opened = dpapi.dpapi_unprotect(payload, sys.stdin.buffer.read() or None)
    print(base64.b64encode(opened if opened is not None else b"\\x00FAIL").decode())
"""

requires_venv3 = pytest.mark.skipif(
    not _PY3.exists(), reason="venv CashControl_3 отсутствует"
)


def _cross(payload: bytes, mode: str, entropy: bytes) -> bytes:
    """Печать/распаковка через ctypes-реализацию _3 в субпроцессе.

    Импорт dpapi тянет логгер приложения — берём последнюю строку
    stdout (ANSI-коды лога сидят в начале).
    """
    proc = subprocess.run(
        [
            str(_PY3),
            "-c",
            _CROSS_SCRIPT,
            base64.b64encode(payload).decode(),
            mode,
        ],
        input=entropy,
        capture_output=True,
        check=True,
    )
    last_line = proc.stdout.strip().splitlines()[-1]
    out = base64.b64decode(last_line)
    if mode == "unseal" and out == b"\x00FAIL":
        pytest.fail("_3 не смог распаковать блоб, запечатанный cashcore")
    return out


def test_round_trip_default_entropy():
    sealed = cashcore.dpapi_protect(b"fernet-key")
    assert isinstance(sealed, bytes) and sealed
    assert cashcore.dpapi_unprotect(sealed) == b"fernet-key"


def test_explicit_entropy():
    sealed = cashcore.dpapi_protect(b"data", entropy=b"entropy-A")
    assert cashcore.dpapi_unprotect(sealed, entropy=b"entropy-A") == b"data"


def test_wrong_entropy_returns_none():
    sealed = cashcore.dpapi_protect(b"secret", entropy=b"entropy-A")
    assert cashcore.dpapi_unprotect(sealed, entropy=b"entropy-B") is None


def test_garbage_blob_returns_none():
    assert cashcore.dpapi_unprotect(b"\x01\x02\x03\x04") is None
    assert cashcore.dpapi_unprotect(b"") is None


@requires_venv3
def test_ctypes_seals_cashcore_opens():
    entropy = b"CashControl.keystore.v1"
    sealed_by_3 = _cross(b"key-from-v3", "seal", entropy)
    assert cashcore.dpapi_unprotect(sealed_by_3, entropy=entropy) == b"key-from-v3"


@requires_venv3
def test_cashcore_seals_ctypes_opens():
    entropy = b"CashControl.keystore.v1"
    sealed_by_core = cashcore.dpapi_protect(b"key-from-v4", entropy=entropy)
    opened = _cross(sealed_by_core, "unseal", entropy)
    assert opened == b"key-from-v4"
