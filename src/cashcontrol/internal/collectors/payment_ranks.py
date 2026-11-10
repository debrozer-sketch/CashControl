"""
Payment type ranks collector — reads paymentTypeRanks from Catalog DB via psql.

Applicable to sco3 cash type. Uses SSH to run psql -d catalog.

Команда и разбор результата — из ``_psql``. Раньше здесь стоял свой
``/usr/bin/psql -h 127.0.0.1`` без разбора ошибок: на кассе, где клиент лежит
не в ``/usr/bin`` и postgres не слушает TCP, команда не могла отработать, а
собственная разборка отдавала «paymentTypeRanks не найдена» — то же враньё, что
было в ``drawer_close`` до правки.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from cashcontrol.core.cash_types import has_feature
from cashcontrol.core.info.collectors._psql import (
    PSQL_SOCKET_MISS_MARKER,
    build_read_command,
    clean_error,
    interpret,
    used_tcp_fallback,
)
from cashcontrol.infrastructure.audit_logger import get_logger

if TYPE_CHECKING:
    from cashcontrol.core.session import CashSession

logger = get_logger()

PROPERTY_KEY = "paymentTypeRanks"

PSQL_CMD = build_read_command(PROPERTY_KEY)


class PaymentRanksCollector:
    """Collects paymentTypeRanks from Catalog database via psql."""

    async def collect(self, session: CashSession) -> dict[str, object]:
        info: dict[str, object] = {
            "payment_ranks_raw": None,
            "payment_ranks_error": None,
        }

        if not has_feature(session, "payment_ranks"):
            info["payment_ranks_skipped"] = "1"
            return info

        if not session.ssh_connected:
            info["payment_ranks_error"] = "SSH не подключён"
            return info

        try:
            result = await session.ssh.execute(PSQL_CMD)
        except Exception as e:
            info["payment_ranks_error"] = clean_error(str(e), 0)
            logger.error(
                f"Failed to collect payment ranks from {session.host}: {e}"
            )
            return info

        if used_tcp_fallback(result):
            logger.debug(
                f"PaymentRanks: unix-сокет не ответил, сработал {session.host} "
                f"по 127.0.0.1 (маркер {PSQL_SOCKET_MISS_MARKER})"
            )

        # Тот же разбор, что в drawer_close: значение / нет psql / нет ключа /
        # прочая ошибка. Свой разбор путал «инструмента нет» с «ключа нет».
        raw, error = interpret(result, PROPERTY_KEY)
        info["payment_ranks_raw"] = raw
        info["payment_ranks_error"] = error
        if error is not None:
            logger.warning(
                f"PaymentRanks: {error} on {session.host}, "
                f"exit={result.exit_code}, stdout={result.stdout!r}, "
                f"stderr={result.stderr!r}"
            )
        return info
