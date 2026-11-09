"""
Drawer close check collector — reads retailOnlyDrawerClose from Catalog DB via psql.

Collects data for all cash types; filtering by type is done in the rule.
Uses SSH to run psql on the cash register.

Путь к psql заранее не известен: на боевой кассе клиент лежит не в
``/usr/bin``, и зашитый путь давал ``sh: /usr/bin/psql: not found`` — без
слова ``error``, поэтому исход «инструмента нет» не отличался от «ключ не
найден». Поиск пути, попытка через сокет с откатом на TCP, запрет ``-f`` и
разбор результата живут в ``_psql``: это общая часть с ``payment_ranks.py``,
и вторая копия той же логике рассинхронизировалась с первой.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from cashcontrol.core.info.collectors._psql import (
    PSQL_NOT_FOUND_ERROR,
    PSQL_NOT_FOUND_MARKER,
    PSQL_SOCKET_MISS_MARKER,
    build_read_command,
    key_not_found_error,
    used_tcp_fallback,
)
from cashcontrol.core.info.collectors._psql import (
    clean_error as _clean_error,
)
from cashcontrol.core.info.collectors._psql import (
    interpret as _interpret,
)
from cashcontrol.infrastructure.audit_logger import get_logger

if TYPE_CHECKING:
    from cashcontrol.core.session import CashSession

logger = get_logger()

# Метки и текст «инструмента нет» переэкспортируются: они относятся к команде
# проверки, а не к денежному ящику, и нужны тестам и читателям модуля.
__all__ = [
    "KEY_NOT_FOUND_ERROR",
    "PROPERTY_KEY",
    "PSQL_CMD",
    "PSQL_NOT_FOUND_ERROR",
    "PSQL_NOT_FOUND_MARKER",
    "PSQL_SOCKET_MISS_MARKER",
    "DrawerCloseCollector",
    "interpret",
]

PROPERTY_KEY = "retailOnlyDrawerClose"

# Собирается из общей функции, чтобы поиск пути и разбор результата нельзя было
# рассинхронизировать: маркер в команде и маркер в разборе — один объект.
PSQL_CMD = build_read_command(PROPERTY_KEY)

# Ключа нет в таблице, хотя psql отработал успешно.
KEY_NOT_FOUND_ERROR = key_not_found_error(PROPERTY_KEY)


def interpret(result) -> tuple[str | None, str | None]:
    """Разобрать результат команды проверки денежного ящика.

    Обёртка над общим разбором с ключом этой проверки: четыре исхода (значение
    / нет psql / нет ключа / прочая ошибка) различаются здесь же, без SSH.
    """
    return _interpret(result, PROPERTY_KEY)


class DrawerCloseCollector:
    """Collects retailOnlyDrawerClose from Catalog database via psql."""

    async def collect(self, session: CashSession) -> dict[str, object]:
        info: dict[str, object] = {
            "drawer_close_raw": None,
            "drawer_close_error": None,
        }

        if not session.ssh_connected:
            info["drawer_close_error"] = "SSH не подключён"
            logger.warning(
                f"DrawerClose: SSH not connected for {session.host}"
            )
            return info

        try:
            result = await session.ssh.execute(PSQL_CMD)
        except Exception as e:
            info["drawer_close_error"] = _clean_error(str(e), 0)
            logger.error(
                f"DrawerClose: exception on {session.host}: {e}"
            )
            return info

        # Отметка для инженера, который поднял уровень журнала до DEBUG: сокет на
        # кассе не отвечает, сработал 127.0.0.1. В раздел «Проблемы» это не
        # идёт — успешная проверка проблемой не является.
        if used_tcp_fallback(result):
            logger.debug(
                f"DrawerClose: unix-сокет не ответил, сработал {session.host} "
                f"по 127.0.0.1 (маркер {PSQL_SOCKET_MISS_MARKER})"
            )

        raw, error = interpret(result)
        info["drawer_close_raw"] = raw
        info["drawer_close_error"] = error
        if error is not None:
            logger.warning(
                f"DrawerClose: {error} on {session.host}, "
                f"exit={result.exit_code}, stdout={result.stdout!r}, "
                f"stderr={result.stderr!r}"
            )
        return info
