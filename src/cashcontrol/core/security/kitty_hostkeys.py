"""Синхронизация доверенных ключей хостов с KiTTY.

KiTTY хранит host keys отдельно от data/known_hosts приложения
(портативный режим: файлы в каталоге SshHostKeys рядом с kitty.exe,
имя файла ``<алгоритм>@<порт>%3A<хост>``, содержимое — пара
``0x<hex>,0x<hex>``). Без переноса KiTTY задаёт свой штатный вопрос
о ключе при первом контакте, даже если приложение уже доверяет хосту.

Форматы содержимого (сверены с фактическими записями KiTTY 0.76):

* ``ssh-rsa`` — ``0x<экспонента>,0x<модуль>`` (mpint без ведущих нулей);
* ``ssh-ed25519`` — ``0x<x>,0x<y>`` — координаты точки кривой Edwards;
  x восстанавливается из сжатого кодирования по RFC 8032.

Прочие алгоритмы пропускаются: файл не создаётся, KiTTY спросит сама.
Существующие записи KiTTY не перезаписываются — право отклонить
изменившийся ключ остаётся за KiTTY.
"""

from __future__ import annotations

import base64
import logging
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pathlib import Path

logger = logging.getLogger("cashcontrol")

_P = 2**255 - 19
_D = (-121665 * pow(121666, _P - 2, _P)) % _P


def _ed25519_coordinates(point: bytes) -> tuple[int, int] | None:
    """RFC 8032: восстановление (x, y) из сжатой кодировки точки."""
    if len(point) != 32:
        return None
    y = int.from_bytes(point, "little") & ((1 << 255) - 1)
    x_parity = point[31] >> 7
    u = (y * y - 1) % _P
    v = (_D * y * y + 1) % _P
    x = u * pow(v, 3, _P) % _P * pow(u * pow(v, 7, _P) % _P, (_P - 5) // 8, _P) % _P
    if (v * x * x) % _P == (-u) % _P:
        x = x * pow(2, (_P - 1) // 4, _P) % _P
    if x % 2 != x_parity:
        x = _P - x
    if (-x * x + y * y - 1 - _D * x * x * y * y) % _P != 0:
        return None
    return x, y


def _mpints(material: bytes, count: int) -> list[bytes] | None:
    """Разбор подряд идущих ssh-mpint."""
    out: list[bytes] = []
    pos = 0
    for _ in range(count):
        if pos + 4 > len(material):
            return None
        n = int.from_bytes(material[pos : pos + 4], "big")
        pos += 4
        out.append(material[pos : pos + n])
        pos += n
    return out if pos == len(material) else None


def kitty_value(wire_blob: bytes) -> str | None:
    """Ключ из ssh-wire (blob known_hosts) в формате записи KiTTY (или None)."""
    decoded = _decode_wire_blob(wire_blob)
    if decoded is None:
        return None
    algorithm, rest = decoded
    if algorithm == "ssh-rsa":
        ints = _mpints(rest, 2)
        if ints is None:
            return None
        e, n = (int.from_bytes(i, "big") for i in ints)
        return f"0x{e:x},0x{n:x}"
    if algorithm == "ssh-ed25519":
        point = _ed25519_point(rest)
        if point is None:
            return None
        coords = _ed25519_coordinates(point)
        if coords is None:
            return None
        x, y = coords
        return f"0x{x:x},0x{y:x}"
    return None


def kitty_algorithm_and_value(wire_blob: bytes) -> tuple[str, str] | None:
    decoded = _decode_wire_blob(wire_blob)
    if decoded is None:
        return None
    algorithm, _rest = decoded
    value = kitty_value(wire_blob)
    if value is None:
        return None
    return algorithm, value


def _decode_wire_blob(blob: bytes) -> tuple[str, bytes] | None:
    """ssh-wire blob → (алгоритм, остаток после имени алгоритма)."""
    if len(blob) < 4:
        return None
    alg_len = int.from_bytes(blob[:4], "big")
    if 4 + alg_len > len(blob):
        return None
    alg = blob[4 : 4 + alg_len].decode("ascii", errors="replace")
    return alg, blob[4 + alg_len :]


def _ed25519_point(rest: bytes) -> bytes | None:
    if len(rest) < 4:
        return None
    n = int.from_bytes(rest[:4], "big")
    if n != 32 or len(rest) < 4 + n:
        return None
    return rest[4 : 4 + n]


def kitty_file_name(algorithm: str, host: str, port: int) -> str:
    return f"{algorithm}@{port}%3A{host}"


def sync_kitty_hostkeys(
    kitty_exe: Path, host: str, port: int, known_hosts_line: str
) -> bool:
    """Перенести одну запись known_hosts в хранилище KiTTY.

    Возвращает True, если запись создана или уже существует.
    """
    parts = known_hosts_line.split()
    if len(parts) < 3:
        return False
    try:
        blob = base64.b64decode(parts[2])
    except (ValueError, TypeError):
        return False
    pair = kitty_algorithm_and_value(blob)
    if pair is None:
        logger.debug("KiTTY: ключ для %s не конвертирован", host)
        return False
    algorithm, value = pair
    keys_dir = kitty_exe.parent / "SshHostKeys"
    target = keys_dir / kitty_file_name(algorithm, host, port)
    if target.exists():
        return True
    try:
        keys_dir.mkdir(parents=True, exist_ok=True)
        target.write_text(value, encoding="ascii")
    except OSError as exc:
        logger.warning("KiTTY: не удалось записать %s: %s", target, exc)
        return False
    logger.info("KiTTY: ключ %s для %s перенесён из known_hosts", algorithm, host)
    return True
