"""Подготовка внешних SSH-клиентов: fingerprints и пароль вне argv.

Внешние клиенты (KiTTY, sshpass, WinSCP) запускаются процессами, и исторически
пароль уезжал в их командную строку — он становился виден любому локальному
пользователю через список процессов. Здесь живёт то, что это убирает:
fingerprint хоста для WinSCP из data/known_hosts и временный файл с паролем.

Модуль не знает про GUI и ничего не запускает: только готовит данные.
"""

from __future__ import annotations

import base64
import hashlib
import os
import struct
import tempfile
from pathlib import Path


def _read_ssh_string(buf: bytes, offset: int) -> tuple[bytes, int]:
    (length,) = struct.unpack_from(">I", buf, offset)
    end = offset + 4 + length
    return buf[offset + 4:end], end


def _key_bits(blob: bytes) -> int:
    """Размер ключа в битах из OpenSSH-блоба.

    Первый элемент блоба — имя алгоритма, дальше формат зависит от алгоритма:
    у RSA это (экспонента, модуль), размер — длина модуля в битах; у ed25519 —
    сам публичный ключ; у ECDSA размер задаёт кривая. WinSCP (наследник PuTTY)
    считает ed25519 за 255 бит, а не 256 — расхождение с OpenSSH здесь
    легитимно.
    """
    algo, offset = _read_ssh_string(blob, 0)
    name = algo.decode("ascii")
    if name == "ssh-rsa":
        _e, offset = _read_ssh_string(blob, offset)
        n, _ = _read_ssh_string(blob, offset)
        return int.from_bytes(n, "big").bit_length()
    if name == "ssh-ed25519":
        return 255
    if name.startswith("ecdsa-sha2-"):
        curve, _ = _read_ssh_string(blob, offset)
        curve_bits = {"nistp256": 256, "nistp384": 384, "nistp521": 521}
        bits = curve_bits.get(curve.decode("ascii"))
        if bits is not None:
            return bits
        raise ValueError(f"неизвестная ECDSA-кривая: {curve.decode('ascii')!r}")
    _key, _ = _read_ssh_string(blob, offset)
    return len(_key) * 8


def fingerprint_entry(line: str) -> str | None:
    """Fingerprint одной строки known_hosts в формате WinSCP.

    Строка вида ``host ssh-rsa AAAA... comment`` превращается в
    ``ssh-rsa 2048 w5gO...`` — ровно то, что WinSCP ждёт в ``-hostkey``:
    алгоритм, биты и base64 SHA256-дайджеста без префикса ``SHA256:``.
    Проверено на bundled WinSCP 6.5.5: формат OpenSSH с префиксом он
    отвергает как несовпадение («Host key does not match configured key
    fingerprint»). Строки с хешем имени хоста (|1|...) или повреждённые
    пропускаются.
    """
    parts = line.split()
    if len(parts) < 3 or parts[0].startswith("|1|"):
        return None
    algo, blob_b64 = parts[1], parts[2]
    try:
        blob = base64.b64decode(blob_b64, validate=True)
    except (ValueError, TypeError):
        return None
    wire_algo, _ = _read_ssh_string(blob, 0)
    if wire_algo.decode("ascii", errors="replace") != algo:
        return None
    try:
        bits = _key_bits(blob)
    except (ValueError, struct.error, IndexError):
        return None
    digest = base64.b64encode(hashlib.sha256(blob).digest()).rstrip(b"=")
    return f"{algo} {bits} {digest.decode('ascii')}"


def read_host_fingerprints(known_hosts: Path, host_expr: str) -> list[str]:
    """Fingerprints всех ключей хоста из known_hosts, в порядке записей.

    Несколько записей — норма: после ротации ключа старая строка остаётся
    (ssh.py дописывает, не перезаписывает). WinSCP принимает их все через
    ``;``.
    """
    try:
        lines = known_hosts.read_text(encoding="utf-8").splitlines()
    except OSError:
        return []
    result = []
    for line in lines:
        parts = line.split(maxsplit=1)
        if not parts or parts[0] != host_expr:
            continue
        entry = fingerprint_entry(line)
        if entry is not None:
            result.append(entry)
    return result


def write_pwfile(password: str) -> Path:
    """Записать пароль во временный файл для внешнего клиента.

    WinSCP читает файл через ``/password=<путь> /passwordsfromfiles``:
    первая строка файла (UTF-8, без BOM) и есть пароль, в командной строке
    остаётся только путь. Каталог временных файлов пользователя закрыт от
    других пользователей, поэтому файл читает только тот же владелец, что
    видел бы пароль и так. Файл удаляет вызвавшая сторона, когда клиент
    его точно прочитал.
    """
    fd, name = tempfile.mkstemp(prefix="cashctl-pw-", suffix=".txt")
    try:
        # BOM обязателен по факту, хотя документация называет его опциональным:
        # без него WinSCP 6.5.5 на этой машине не распознавал UTF-8 и искажал
        # не-ASCII символы пароля (кириллица приходила на сервер как '?').
        with os.fdopen(fd, "w", encoding="utf-8-sig", newline="") as f:
            f.write(password)
    except Exception:
        Path(name).unlink(missing_ok=True)
        raise
    return Path(name)
