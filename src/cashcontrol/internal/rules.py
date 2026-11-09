"""
Diagnostics — declarative checks over collected info.

Each check is a DiagnosticCheck subclass inspecting the CashInfoSnapshot
and returning a ProblemIssue when something is wrong. Checks are
registered in DIAGNOSTIC_CHECKS.
"""

from __future__ import annotations

import json
from dataclasses import replace
from typing import TYPE_CHECKING

from cashcontrol.core.cash_types import has_feature
from cashcontrol.core.info.diagnostics import DiagnosticCheck, ProblemIssue
from cashcontrol.core.info.info_manager import CollectionStatus
from cashcontrol.infrastructure.audit_logger import get_logger

if TYPE_CHECKING:
    from cashcontrol.core.info.info_manager import CashInfoSnapshot

logger = get_logger()

# Публичный резолвер Google. На кассе имена внутренних служб через него не
# ищутся, поэтому его присутствие в списке — признак неверной настройки.
_PUBLIC_DNS_SERVER = "8.8.8.8"


_REFERENCE_PAYMENT_RANKS = {
    "paymentTypesRanks": [
        {"paymentId": "BankCardPaymentEntity", "bankId": "Сбербанк", "fastAccessRank": 1, "rank": 1},
        {"paymentId": "BankQRPaymentEntity", "bankId": "ГазпромБанк СБП", "fastAccessRank": 2, "rank": 2},
    ],
    "paymentTypesWithCounterpartyRanks": [
        {"paymentId": "BankCardPaymentEntity", "bankId": "Сбербанк", "fastAccessRank": 1, "rank": 1},
        {"paymentId": "BankQRPaymentEntity", "bankId": "ГазпромБанк СБП", "fastAccessRank": 2, "rank": 2},
    ],
}


class BankUsbModeCheck(DiagnosticCheck):
    """Банк: EnableUSB=1 — проверка, что USB-режим включён."""

    id = "bank_usb_mode"

    def check(self, snapshot: CashInfoSnapshot, cash_type: str) -> ProblemIssue | None:
        if snapshot.bank_terminal.data.get("bank_usb_mode") == "1":
            return ProblemIssue("Банк", "EnableUSB=1")
        return None


class PaymentRanksCheck(DiagnosticCheck):
    """SCO3: проверка paymentTypeRanks в БД."""

    id = "payment_ranks"

    def applies_to(self, cash_type: str) -> bool:
        return has_feature(cash_type, "payment_ranks")

    def check(self, snapshot: CashInfoSnapshot, cash_type: str) -> ProblemIssue | None:
        data = snapshot.payment_ranks.data
        raw = data.get("payment_ranks_raw")
        if raw is None:
            # Причина обязана попасть в текст, как в DrawerCloseCheck: коллектор
            # различает «нет psql» и «нет ключа», а прежний текст описывал оба
            # случая одинаково и ничего не подсказывал.
            reason = data.get("payment_ranks_error")
            message = "не удалось получить данные из БД"
            if reason:
                message = f"{message}: {reason}"
            return ProblemIssue("Типы оплат", message, "error")
        try:
            parsed = json.loads(raw) if isinstance(raw, str) else raw
        except json.JSONDecodeError:
            return ProblemIssue("Типы оплат", "некорректный JSON в БД", "error")

        if parsed != _REFERENCE_PAYMENT_RANKS:
            return ProblemIssue("Типы оплат", "некорректные типы оплат", "warning")
        return None


class DrawerCloseCheck(DiagnosticCheck):
    """POS/Touch: проверка retailOnlyDrawerClose."""

    id = "drawer_close"

    def applies_to(self, cash_type: str) -> bool:
        return has_feature(cash_type, "drawer_close")

    def check(self, snapshot: CashInfoSnapshot, cash_type: str) -> ProblemIssue | None:
        data = snapshot.drawer_close.data
        raw = data.get("drawer_close_raw")
        if raw is None:
            # Причина обязана попасть в текст: коллектор различает «нет psql»
            # и «нет ключа», а «не удалось получить данные из БД» одинаково
            # описывает оба случая и ни с чем не подсказывает, что делать.
            reason = data.get("drawer_close_error")
            message = "не удалось получить данные из БД"
            if reason:
                message = f"{message}: {reason}"
            return ProblemIssue("Денежный ящик", message, "error")
        val = raw.strip().lower() if isinstance(raw, str) else str(raw).lower()
        if val in ("true", "t"):
            return ProblemIssue(
                "Денежный ящик", "возможна ошибка Закройте денежный ящик", "warning"
            )
        return None


class DnsCheck(DiagnosticCheck):
    """DNS: публичный 8.8.8.8 или отсутствие серверов.

    ``applies_to`` не переопределён — так же, как у ``BankUsbModeCheck``.
    Привязывать проверку к типу кассы нечего: секция ``dns`` собирается всем
    типам (в ``ALL_SECTIONS`` она безусловно), и корпоративный резолвер нужен
    каждой, у которой касса ходит в сеть.

    Серьёзность по образцу соседних проверок: значение прочитано, но неверное —
    ``warning`` (как ``drawer_close``), данных или чтения нет — ``error`` (как
    ``payment_ranks``).
    """

    id = "dns"

    def check(self, snapshot: CashInfoSnapshot, cash_type: str) -> ProblemIssue | None:
        section = snapshot.dns
        data = section.data
        reason = data.get("dns_error")
        if reason:
            # Причина идёт в текст целиком, как в PaymentRanksCheck и
            # DrawerCloseCheck: коллектор пишет в dns_error готовую для
            # оператора фразу («/etc/resolv.conf не прочитан: ...», «SSH не
            # подключён»), и ничего не добавляет. Обёртка «не удалось прочитать
            # /etc/resolv.conf» задвоила бы путь и ничего бы не уточнила.
            return ProblemIssue("DNS", str(reason), "error")

        if section.status is not CollectionStatus.COMPLETE:
            # Секция не дошла до состояния «прочитали» (таймаут, обрыв): данных
            # о серверах нет вообще. Утверждать «не заданы» здесь нельзя —
            # оператор пошёл бы править resolv.conf из-за сбоя сбора.
            detail = section.error or "сбор данных не завершён"
            return ProblemIssue("DNS", f"проверка DNS не выполнена: {detail}", "error")

        servers = data.get("dns_servers") or []
        if not servers:
            return ProblemIssue("DNS", "серверы имён не заданы", "error")
        if any(str(s).strip() == _PUBLIC_DNS_SERVER for s in servers):
            # Раньше здесь стояло «публичный DNS вместо корпоративного».
            # Проверка не знает, каким должен быть резолвер на этой кассе:
            # у разных площадок он свой, и «корпоративного» в коде просто
            # нет. Текст обещал знание, которого у него нет.
            return ProblemIssue(
                "DNS",
                f"используется {_PUBLIC_DNS_SERVER}, нужно изменить",
                "warning",
            )
        return None


DIAGNOSTIC_CHECKS: list[DiagnosticCheck] = [
    BankUsbModeCheck(),
    PaymentRanksCheck(),
    DrawerCloseCheck(),
    DnsCheck(),
]


class ProblemChecker:
    """Runs all registered checks against a snapshot and collects issues."""

    def __init__(self) -> None:
        self._checks: list[DiagnosticCheck] = DIAGNOSTIC_CHECKS
        from cashcontrol.core.info.toml_rules import TomlRuleChecker

        self._toml_rules = TomlRuleChecker().load()

    def check(
        self, snapshot: CashInfoSnapshot, cash_type: str
    ) -> list[ProblemIssue]:
        issues: list[ProblemIssue] = []
        for check in self._checks:
            try:
                if not check.applies_to(cash_type):
                    continue
                issue = check.check(snapshot, cash_type)
                if issue is not None:
                    issues.append(replace(issue, check_id=check.id))
            except Exception as exc:
                # Сбой одной проверки не валит весь анализ, но обязан быть
                # виден: молчаливый pass скрывает поломку проверки.
                logger.warning(
                    f"Диагностика {check.id} не выполнена для {cash_type}: {exc}"
                )
        for rule in self._toml_rules:
            try:
                issue = rule.check(snapshot, cash_type)
                if issue is not None:
                    issues.append(issue)
            except Exception as exc:
                logger.warning(f"TOML-правило не выполнено: {exc}")
        return issues
