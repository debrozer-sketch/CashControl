"""Внутренние сборщики: то, что не уходит в публичный репозиторий.

Публичная сборка — это тот же исходник без каталога ``internal/``. Реестр
импортирует пакет один раз и молча работает дальше, если его нет, поэтому
публичная версия не знает ни про эти сборщики, ни про их заголовки.

Сюда же относятся диагностические проверки и починка: правила с названиями
банков и фиксы настройки DNS и денежного ящика — данные конкретного
торговца, а не программы.
"""

from __future__ import annotations

from cashcontrol.core.info.registry import CollectorSpec

_C = "cashcontrol.internal.collectors"

# Порядок (поле order) продолжает нумерацию публичных секций: секции
# показываются в том же порядке, что и до разделения сборок.
SPECS: tuple[CollectorSpec, ...] = (
    CollectorSpec(
        "fiscal_printer", f"{_C}.fiscal_printer", "FiscalPrinterCollector",
        "fiscal_printer", "Фискальный регистратор", "equipment", 3, 0,
    ),
    CollectorSpec(
        "bank_terminal", f"{_C}.bank_terminal", "BankTerminalCollector",
        "bank_terminal", "Банковский терминал", "equipment", 8, 5,
    ),
    CollectorSpec(
        "dns_info", f"{_C}.dns_info", "DNSInfoCollector",
        "dns", "DNS", "other", 9, 0,
    ),
    CollectorSpec(
        "loymax", f"{_C}.loymax", "LoymaxCollector",
        "loymax", "Loymax", "other", 10, 1,
    ),
    CollectorSpec(
        "qrid", f"{_C}.qrid", "QRIDCollector",
        "qrid", "QRID (Газпром СБП)", "other", 11, 2,
    ),
    CollectorSpec(
        "connection", f"{_C}.connection", "ConnectionCollector",
        "connection", "", None, 12,
    ),
    # Служебные: собираются ради диагностических проверок и в панели не рисуются.
    CollectorSpec(
        "payment_ranks", f"{_C}.payment_ranks", "PaymentRanksCollector",
        "payment_ranks", "", None, 13,
    ),
    CollectorSpec(
        "drawer_close", f"{_C}.drawer_close", "DrawerCloseCollector",
        "drawer_close", "", None, 14,
    ),
)

__all__ = ["SPECS"]
