"""Перенос доверенных ключей в хранилище KiTTY (core.security.kitty_hostkeys).

Форматы сверены с фактическими записями KiTTY 0.76 в портативном режиме:
ssh-ed25519 — координаты точки ``0x<x>,0x<y>``, ssh-rsa — ``0x<e>,0x<n>``.
Регрессия: без переноса KiTTY задавала собственный вопрос о ключе при
первом контакте, хотя приложение уже доверяло хосту по data/known_hosts.
"""

from __future__ import annotations

import base64

from cashcontrol.core.security.kitty_hostkeys import (
    kitty_file_name,
    kitty_value,
    sync_kitty_hostkeys,
)

ED25519_BODY = (
    "AAAAC3NzaC1lZDI1NTE5AAAAIPK8Vt4zGz3gxHFcWE3qekb2qcWmxztxbn4WhJ501UNo"
)
# Реальная запись из soft/SshHostKeys для этого же ключа
ED25519_KITTY = (
    "0xa3d1fa595c3f943fd0beba2aa4aef503596650b503ba6baa1bc5ff2e69639c0,"
    "0x6843d5749e84167e6e713bc7a6c5a9f6467aea4d585c71c4e03d1b33de56bcf2"
)
RSA_BODY = (
    "AAAAB3NzaC1yc2EAAAADAQABAAAAgwCy4oQ7fTCp5GpKTPTD/epy0hpXrFxV2ThjITi7oOblxNst24oP+2TSNNU68u7/4LwHGS+p+Dze/Uvuym3gGrCMNrAOLv7Y4d81ydmf0UB9At6DARnaXg+40U9OF66O/ky0y4X1hKZzuV8iBFzhXY3EI+o577P5YqAlrzlw6ovun7xv"
)


def test_ed25519_wire_to_kitty_pair():
    blob = base64.b64decode(ED25519_BODY)
    assert kitty_value(blob) == ED25519_KITTY


def test_rsa_wire_to_kitty_pair():
    value = kitty_value(base64.b64decode(RSA_BODY))
    assert value is not None
    exp, mod = value.split(",")
    assert exp == "0x10001"
    assert mod.startswith("0xb2e2843b7d30a9e4")


def test_sync_creates_file_without_overwrite(tmp_path):
    exe = tmp_path / "kitty.exe"
    exe.write_bytes(b"")
    line = f"172.18.105.97 ssh-ed25519 {ED25519_BODY}"

    assert sync_kitty_hostkeys(exe, "172.18.105.97", 22, line) is True
    target = tmp_path / "SshHostKeys" / kitty_file_name("ssh-ed25519", "172.18.105.97", 22)
    assert target.read_text(encoding="ascii") == ED25519_KITTY

    target.write_text("0x1,0x2", encoding="ascii")
    sync_kitty_hostkeys(exe, "172.18.105.97", 22, line)
    assert target.read_text(encoding="ascii") == "0x1,0x2", (
        "существующая запись KiTTY перезаписана"
    )


def test_non_22_port_uses_bracket_host_expression(tmp_path):
    exe = tmp_path / "kitty.exe"
    exe.write_bytes(b"")
    line = f"10.0.0.5 ssh-ed25519 {ED25519_BODY}"

    sync_kitty_hostkeys(exe, "10.0.0.5", 2222, line)
    target = tmp_path / "SshHostKeys" / kitty_file_name("ssh-ed25519", "10.0.0.5", 2222)
    assert target.exists()
    assert target.name == "ssh-ed25519@2222%3A10.0.0.5"
