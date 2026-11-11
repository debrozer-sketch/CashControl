"""Батч HW-коллекторов: один execute вместо серии cat.

Кусок 6. keyboard/customer_display/barcode_scanner/scales читают
конфигурационные XML и (scanner/scales) USB-дерево. Kernel-скрипт
(``cashcore.info_build_hw_batch``) отдаёт все файлы между маркерами
одним exec; разбор XML остаётся в коллекторах без изменений. Сбой
execute — пустой словарь: секции отрабатывают «файл не найден», как
раньше, модель волн не ломается (кросс-секционного кэша нет —
решение куска 5).
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from cashcontrol.core.native import cashcore

if TYPE_CHECKING:
    from cashcontrol.core.session import CashSession

# Ключи маркеров ядра; паритет закреплён тестом
# test_python_keys_match_kernel.
HW_KEYS = (
    "keyboard",
    "display",
    "scanner",
    "scales_shtrih",
    "scales_massa",
    "scales",
    "usb",
)


def parse_hw_batch(stdout: str) -> dict[str, str]:
    """Разрез вывода батча через ядро; unknown-ключи отбрасываются."""
    raw = cashcore.info_parse_hw_batch(stdout)
    return {k: v for k, v in raw.items() if k in HW_KEYS}


async def read_hw_batch(session: CashSession) -> dict[str, str]:
    """Один execute батча; сбой транспорта → пустой словарь."""
    try:
        result: Any = await session.ssh.execute(cashcore.info_build_hw_batch())
    except Exception:
        return {}
    if not result.success:
        return {}
    return parse_hw_batch(result.stdout or "")


def usb_ids_from_batch(sections: dict[str, str]) -> set[str]:
    """Множество vendor:product из usb-секции (lowercase, чистка пустых)."""
    return {
        line.strip().lower()
        for line in sections.get("usb", "").splitlines()
        if ":" in line
    }
