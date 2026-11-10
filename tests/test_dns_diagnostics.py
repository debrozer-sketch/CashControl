"""Проверка DNS: 8.8.8.8 и пустой список серверов — проблема.

Пользователь с боевой кассы: «проверку DNS переделать: если там попадается
8.8.8.8 или вообще пусто, то это — проблема. Отобразить в блоке». До правки
ни то, ни другое в блоке «Проблемы» не появлялось: коллектор писал данные, а
проверки по секции ``dns`` не существовало вовсе.

Правило, которое проверяется здесь:

* ``dns_servers`` содержит 8.8.8.8 — публичный резолвер вместо корпоративного;
* серверов нет вовсе — DNS не настроен (файл прочитан, строк nameserver нет);
* ``dns_error`` заполнен — файл не прочитан, и причина обязана попасть в текст
  проблемы, как в ``PaymentRanksCheck`` и ``DrawerCloseCheck``;
* корректные серверы — проблемы нет.

Отдельно сторожит, что секция, не дошедшая до состояния «прочитали», не
объявляется «серверами не настроены»: данных о серверах в такой секции нет
вообще, и оператор пошёл бы править ``resolv.conf`` из-за сбоя сбора.
"""

from __future__ import annotations

import asyncio

import pytest

from cashcontrol.core.info.info_manager import (
    CashInfoSnapshot,
    CollectionStatus,
)
from cashcontrol.internal import rules
from cashcontrol.internal.collectors.dns_info import DNSInfoCollector

PUBLIC = rules._PUBLIC_DNS_SERVER
CORPORATE = ["172.18.0.202", "77.88.8.8"]


def _snapshot(servers=None, error=None, status=CollectionStatus.COMPLETE):
    """Снимок с секцией dns в том виде, в котором её оставляет коллектор.

    Ключи ``dns_servers`` и ``dns_error`` пишутся всегда, даже когда значения
    пустые, поэтому «прочитали, серверов нет» отличается от «секция не
    собиралась».
    """
    snap = CashInfoSnapshot(host="172.18.105.97")
    snap.dns.data = {"dns_servers": servers, "dns_error": error}
    snap.dns.status = status
    return snap


def _issue(snapshot, cash_type="pos"):
    return rules.DnsCheck().check(snapshot, cash_type)


def _checker_issues(snapshot, cash_type="pos"):
    return rules.ProblemChecker().check(snapshot, cash_type)


# ── Требование пользователя ────────────────────────────────────────────

def test_public_dns_is_a_problem():
    issue = _issue(_snapshot(servers=[*CORPORATE, PUBLIC]))

    assert issue is not None, "8.8.8.8 в списке серверов не признан проблемой"
    assert issue.section == "DNS"
    assert PUBLIC in issue.message, "текст не называет, какой именно сервер смущает"


def test_no_servers_at_all_is_a_problem():
    """Файл прочитан, строк nameserver нет — это поломка, а не пустое поле."""
    issue = _issue(_snapshot(servers=None))

    assert issue is not None, "пустой список серверов не признан проблемой"
    assert issue.severity == "error"
    assert "не заданы" in issue.message


def test_empty_list_is_treated_like_missing_servers():
    assert _issue(_snapshot(servers=[])) is not None


def test_corporate_servers_are_not_a_problem():
    assert _issue(_snapshot(servers=CORPORATE)) is None


@pytest.mark.parametrize("cash_type", ["pos", "touch", "sco", "sco3"])
def test_check_runs_for_every_cash_type(cash_type):
    """Привязки к типу кассы нет: секция dns собирается всем типам."""
    assert _issue(_snapshot(servers=[*CORPORATE, PUBLIC]), cash_type) is not None
    assert _issue(_snapshot(servers=CORPORATE), cash_type) is None


# ── Причина сбоя чтения обязана быть в тексте ──────────────────────────

def test_read_failure_problem_carries_the_reason():
    reason = "/etc/resolv.conf не прочитан: cat: /etc/resolv.conf: No such file"
    issue = _issue(_snapshot(servers=None, error=reason))

    assert issue is not None, "сбой чтения не попал в блок «Проблемы»"
    assert issue.severity == "error"
    assert "No such file" in issue.message, (
        "причина подменена своей догадкой — оператор не поймёт, что искать"
    )


def test_ssh_down_reason_is_not_swallowed_by_generic_text():
    issue = _issue(_snapshot(servers=None, error="SSH не подключён"))

    assert issue is not None
    assert "SSH не подключён" in issue.message


# ── Секция, которая не дошла до состояния «прочитали» ──────────────────

def test_uncollected_section_is_not_reported_as_missing_servers():
    """Таймаут сбора не должен выглядеть как «серверы не настроены»."""
    snap = _snapshot(status=CollectionStatus.TIMEOUT)
    snap.dns.data = {}

    issue = _issue(snap)

    assert issue is not None, "невыполненная проверка не сообщена вовсе"
    assert "не заданы" not in issue.message, (
        "данных о серверах нет вообще — утверждать «не заданы» нельзя, "
        "оператор начнёт править resolv.conf из-за сбоя сбора"
    )


def test_section_error_text_reaches_the_problem():
    snap = _snapshot(status=CollectionStatus.ERROR)
    snap.dns.data = {}
    snap.dns.error = "обрыв SSH"

    issue = _issue(snap)

    assert issue is not None
    assert "обрыв SSH" in issue.message


# ── Регистрация: без неё правило молча не работало бы ──────────────────

def test_dns_check_is_registered():
    assert "dns" in {c.id for c in rules.DIAGNOSTIC_CHECKS}, (
        "DnsCheck не в DIAGNOSTIC_CHECKS — блок «Проблемы» его не покажет"
    )


@pytest.mark.parametrize(
    "servers,error,fragment",
    [
        ([*CORPORATE, PUBLIC], None, PUBLIC),
        (None, None, "не заданы"),
        (None, "SSH не подключён", "SSH не подключён"),
    ],
)
def test_problem_reaches_the_problems_block_through_the_checker(
    servers, error, fragment
):
    """Сквозной путь: сбор → ProblemChecker → блок «Проблемы»."""
    snap = _snapshot(servers=servers, error=error)

    issues = _checker_issues(snap, "pos")

    assert any(
        i.section == "DNS" and fragment in i.message for i in issues
    ), "проверка зарегистрирована, но в блок «Проблемы» ничего не попало"


def test_collector_output_drives_the_checker():
    """Данные настоящего коллектора, а не нарисованный словарь."""

    class _Result:
        stdout = "search etk.local\nnameserver 172.18.0.202\nnameserver 8.8.8.8\n"
        stderr = ""
        exit_code = 0

    class _SSH:
        async def execute(self, command, timeout: float = 30.0):
            return _Result()

    class _Session:
        host = "172.18.105.97"
        ssh_connected = True
        ssh = _SSH()

    data = asyncio.run(DNSInfoCollector().collect(_Session()))
    snap = _snapshot(servers=data["dns_servers"], error=data["dns_error"])

    assert data["dns_servers"] == ["172.18.0.202", "8.8.8.8"]
    assert any(i.section == "DNS" for i in _checker_issues(snap, "pos"))
