"""Fingerprints для WinSCP.

Векторы сняты ssh-keygen (OpenSSH), формат — по тому, что отдаёт bundled
WinSCP 6.5.5: алгоритм, биты (у ed25519 — 255, счёт PuTTY) и base64
SHA256-дайджеста без префикса. Ожидаемые строки заранее известны, поэтому
тест ловит и разбор блоба, и длину ключа, и сам digest.
"""

from __future__ import annotations

from cashcontrol.core.security.external_tools import (
    fingerprint_entry,
    read_host_fingerprints,
    write_pwfile,
)

ED25519_BLOB = (
    "AAAAC3NzaC1lZDI1NTE5AAAAILsEs2ZyNWIknN9+l9YqCzFHi0TJI4/lenZWWqg7rCPa"
)
ED25519_EXPECTED = (
    "ssh-ed25519 255 cdfiCFiCZKBCVGEZVR6sFt3H3W6zGa+NIw9ifnWZO8s"
)

RSA_BLOB = (
    "AAAAB3NzaC1yc2EAAAADAQABAAABAQC6z0o/douMOSqrjVicisuSO3ifI/6PgswK8r4yFVF"
    "pmrlxdv8GbDpiq0wPBUB01NW0cnNinqAAMHStPvcEgUVJxdokg3xtNb4e6ulb5OYAJR9zPL"
    "M4dZxMgvu7RUmJbW7gVrYyA8UbgeKaMfReGB7WAfEuRIc++RI7RQgI4KCVA8bHOvNYepO1q"
    "lcwm9e1smW/NVNJiiVXkWE2f7pD9UV7s8xtuqXP9QcoqwK1A12u99XkOdzcED4dNK8zIAKE"
    "hG3GKBrTIwPQGSi0Pck3Wk42NQDP9U05wYnKQzqdS6YE71LwwlT3O/PpQGNp5AjZJ5SHR3D"
    "bYTltiZrdLHwWa8tV"
)
RSA_EXPECTED = (
    "ssh-rsa 2048 w5gO45642CB4aA9cPI3tcNgHxGlNT77RMUP+uN6ZSOM"
)


def test_ed25519_fingerprint():
    assert fingerprint_entry(f"host ssh-ed25519 {ED25519_BLOB} test-ed") == (
        ED25519_EXPECTED
    )


def test_rsa_fingerprint():
    assert fingerprint_entry(f"host ssh-rsa {RSA_BLOB} test-rsa") == RSA_EXPECTED


def _ecdsa_line_and_expected(bits: int):
    """Строка known_hosts и ожидание для ECDSA-ключа заданной кривой."""
    import base64
    import hashlib

    import asyncssh

    curves = {256: "nistp256", 384: "nistp384", 521: "nistp521"}
    key = asyncssh.generate_private_key(f"ecdsa-sha2-{curves[bits]}")
    pub = key.export_public_key().decode("ascii")
    algo, blob_b64 = pub.split()[:2]
    blob = base64.b64decode(blob_b64)
    digest = base64.b64encode(hashlib.sha256(blob).digest()).rstrip(b"=")
    expected = f"{algo} {bits} {digest.decode('ascii')}"
    return f"host {pub}", expected


def test_ecdsa_p256_bits_from_curve():
    """Биты P-256 берутся из кривой, а не из имени 'nistp256'.

    Регрессия: имя кривой считалось ключом (8 символов → 64 бита), и
    WinSCP отвергал fingerprint несовпадением размера.
    """
    line, expected = _ecdsa_line_and_expected(256)
    assert fingerprint_entry(line) == expected


def test_ecdsa_p384_and_p521_bits():
    for bits in (384, 521):
        line, expected = _ecdsa_line_and_expected(bits)
        assert fingerprint_entry(line) == expected


def test_hashed_hostname_line_skipped():
    line = f"|1|abcdef=|ghijkl= ssh-ed25519 {ED25519_BLOB}"
    assert fingerprint_entry(line) is None


def test_garbage_line_skipped():
    assert fingerprint_entry("host ssh-rsa not-base64!") is None
    assert fingerprint_entry("host ssh-rsa") is None
    assert fingerprint_entry("") is None


def test_algo_mismatch_skipped():
    assert fingerprint_entry(f"host ssh-rsa {ED25519_BLOB}") is None


def test_read_host_fingerprints_collects_all_entries(tmp_path):
    kh = tmp_path / "known_hosts"
    kh.write_text(
        "\n".join([
            f"172.17.45.2 ssh-rsa {RSA_BLOB}",
            f"other-host ssh-ed25519 {ED25519_BLOB}",
            f"172.17.45.2 ssh-ed25519 {ED25519_BLOB}",
        ]) + "\n",
        encoding="utf-8",
    )
    assert read_host_fingerprints(kh, "172.17.45.2") == [
        RSA_EXPECTED,
        ED25519_EXPECTED,
    ]


def test_read_host_fingerprints_port_expr(tmp_path):
    kh = tmp_path / "known_hosts"
    kh.write_text(f"[10.0.0.1]:2222 ssh-ed25519 {ED25519_BLOB}\n", encoding="utf-8")
    assert read_host_fingerprints(kh, "[10.0.0.1]:2222") == [ED25519_EXPECTED]
    assert read_host_fingerprints(kh, "10.0.0.1") == []


def test_read_host_fingerprints_missing_file(tmp_path):
    assert read_host_fingerprints(tmp_path / "absent", "host") == []


def test_write_pwfile_roundtrip():
    pwfile = write_pwfile("p@ss w0rd-ру")
    try:
        # utf-8-sig: WinSCP без BOM не распознаёт UTF-8 и искажает не-ASCII
        assert pwfile.read_text(encoding="utf-8-sig") == "p@ss w0rd-ру"
        assert pwfile.read_bytes().startswith(b"\xef\xbb\xbf")
    finally:
        pwfile.unlink()
    assert not pwfile.exists()
