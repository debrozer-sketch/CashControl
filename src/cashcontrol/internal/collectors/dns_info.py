"""DNS info collector — reads /etc/resolv.conf and extracts nameserver IPs.

Правило разбора: причина неудачи видна оператору, и «прочитали, имён серверов
нет» отличается от «файл не прочитан». Различить их одними данными нельзя,
поэтому первое — обычное состояние секции (COMPLETE, поле пустое), второе —
записанная ``dns_error``, из-за которой секция помечается ошибкой. Раньше
условие ``if result.success:`` глотало любой отказ, и оператор видел пустую
секцию без причины: файл не найден, нет прав, оборвался SSH — всё выглядело
одинаково.
"""

from __future__ import annotations

import re
from typing import TYPE_CHECKING

from cashcontrol.infrastructure.audit_logger import get_logger

if TYPE_CHECKING:
    from cashcontrol.core.session import CashSession

logger = get_logger()

RESOLV_PATH = "/etc/resolv.conf"

_ERROR_MAX_LEN = 200

_NAMESPACES = re.compile(
    r"^\s*nameserver\s+((?:\d{1,3}\.){3}\d{1,3})\s*$",
    re.MULTILINE | re.IGNORECASE,
)


def _read_failure(stderr: str, exit_code: int) -> str:
    """Причина, по которой resolv.conf не прочитан.

    Текст cat (в нём есть и «No such file or directory», и «Permission
    denied») полезнее собственной догадки, поэтому он идёт в сообщение.
    """
    text = " ".join((stderr or "").split())
    if not text:
        return f"Команда чтения {RESOLV_PATH} вернула код {exit_code}"
    if len(text) > _ERROR_MAX_LEN:
        text = text[:_ERROR_MAX_LEN] + "…"
    return f"{RESOLV_PATH} не прочитан: {text}"


class DNSInfoCollector:
    """Collects DNS servers from /etc/resolv.conf."""

    async def collect(self, session: CashSession) -> dict[str, object]:
        info: dict[str, object] = {
            "dns_servers": None,
            "dns_error": None,
        }

        if not session.ssh_connected:
            info["dns_error"] = "SSH не подключён"
            return info

        try:
            result = await session.ssh.execute(f"cat {RESOLV_PATH}")
        except Exception as e:
            info["dns_error"] = f"{RESOLV_PATH} не прочитан: {e}"
            logger.error(
                f"Failed to collect DNS info from {session.host}: {e}"
            )
            return info

        if result.exit_code != 0:
            info["dns_error"] = _read_failure(result.stderr, result.exit_code)
            logger.warning(
                f"DNSInfo: {info['dns_error']} on {session.host}, "
                f"exit={result.exit_code}"
            )
            return info

        # Файл прочитан. Имён серверов в нём может не быть — это данные, а не
        # сбой, поэтому секция остаётся зелёной и пустой. Ошибку сюда не пишем:
        # иначе «DNS не настроен» и «файл не прочитан» стали бы одним текстом.
        servers = _NAMESPACES.findall(result.stdout or "")
        if servers:
            info["dns_servers"] = servers
        else:
            logger.info(
                f"DNSInfo: {RESOLV_PATH} прочитан, строк nameserver нет "
                f"on {session.host}"
            )
        return info
