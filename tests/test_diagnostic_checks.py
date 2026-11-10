"""Диагностические проверки payment_ranks и drawer_close.

Регрессия: обе проверки читали ``snapshot.payment_ranks`` и
``snapshot.drawer_close``, которых не было в ``CashInfoSnapshot``.
Исключение проглатывалось ``except Exception: pass`` в
``ProblemChecker.check``, поэтому проверки молча возвращали пустой список и
никогда не выполнялись. Коллекторы при этом были зарегистрированы, но их
секции отсутствовали в ``ALL_SECTIONS`` и ``_SECTIONS``, так что данные не
собирались вовсе. Фичи объявлены в ``sco3.toml`` (payment_ranks) и
``pos.toml``/``touch.toml`` (drawer_close), то есть это был заявленный, но
структурно мёртвый код.
"""

from __future__ import annotations

import json

import pytest

from cashcontrol.core.info.info_manager import (
    _SECTIONS,
    ALL_SECTIONS,
    SECTION_GROUPS,
    CashInfoSnapshot,
)
from cashcontrol.internal import rules


def _issues(snapshot, cash_type) -> list[rules.ProblemIssue]:
    return rules.ProblemChecker().check(snapshot, cash_type)


# ── Секции реально собираются ───────────────────────────────────────────

@pytest.mark.parametrize("section", ["payment_ranks", "drawer_close"])
def test_section_is_collected(section):
    assert section in ALL_SECTIONS, f"{section} не попадает в collect_all()"
    assert section in _SECTIONS, f"{section} не попадает в _build_collectors()"


@pytest.mark.parametrize("section", ["payment_ranks", "drawer_close"])
def test_section_exists_on_snapshot(section):
    """Секция доступна на снимке — иначе проверка её не увидит.

    Проверяется не поле датакласса, а get_section: состав секций задаёт
    реестр, и служебные секции появляются в __post_init__.
    """
    snapshot = CashInfoSnapshot(host="h")
    assert snapshot.get_section(section) is not None
    assert snapshot.get_section(section).name == section


@pytest.mark.parametrize("section", ["payment_ranks", "drawer_close"])
def test_section_is_not_rendered_in_ui(section):
    """Служебные секции не должны появляться в панели информации."""
    assert all(
        section not in group for group in SECTION_GROUPS.values()
    ), f"{section} попал в SECTION_GROUPS и будет отрисован как обычная секция"


def test_gui_ignores_unknown_sections():
    """GUI обязан молча пропускать секции без группы."""
    from cashcontrol.gui.cash_session_widget import _group_of

    for section in ("payment_ranks", "drawer_close"):
        assert _group_of(section) is None


# ── Проверки реально срабатывают ────────────────────────────────────────

def test_payment_ranks_detects_wrong_ranks():
    snap = CashInfoSnapshot(host="h")
    snap.payment_ranks.data = {"payment_ranks_raw": json.dumps({"paymentTypesRanks": []})}

    issues = _issues(snap, "sco3")
    assert any("оплат" in i.message for i in issues), (
        "некорректные типы оплат не обнаружены"
    )


def test_payment_ranks_accepts_reference_value():
    snap = CashInfoSnapshot(host="h")
    snap.payment_ranks.data = {
        "payment_ranks_raw": json.dumps(rules._REFERENCE_PAYMENT_RANKS)
    }
    assert not any("оплат" in i.message for i in _issues(snap, "sco3"))


def test_payment_ranks_reports_missing_data():
    snap = CashInfoSnapshot(host="h")
    snap.payment_ranks.data = {"payment_ranks_raw": None}

    issues = _issues(snap, "sco3")
    # Сектор в условии, а не просто severity: после появления проверки dns
    # любая секция с невыполненным сбором даёт error, и общее «есть error»
    # перестало бы проверять именно payment_ranks.
    assert any(
        i.severity == "error" and i.section == "Типы оплат" for i in issues
    ), "отсутствие данных из БД не сообщается"


def test_payment_ranks_reports_broken_json():
    snap = CashInfoSnapshot(host="h")
    snap.payment_ranks.data = {"payment_ranks_raw": "{ не json"}

    issues = _issues(snap, "sco3")
    assert any("JSON" in i.message for i in issues)


def test_drawer_close_detects_retail_only_true():
    snap = CashInfoSnapshot(host="h")
    snap.drawer_close.data = {"drawer_close_raw": "true"}

    issues = _issues(snap, "pos")
    assert any("ящик" in i.message for i in issues), (
        " retailOnlyDrawerClose=true не обнаружен"
    )


def test_drawer_close_accepts_false():
    snap = CashInfoSnapshot(host="h")
    snap.drawer_close.data = {"drawer_close_raw": "false"}
    assert not any("ящик" in i.message for i in _issues(snap, "pos"))


def test_drawer_close_applies_to_pos_and_touch():
    for cash_type in ("pos", "touch"):
        snap = CashInfoSnapshot(host="h")
        snap.drawer_close.data = {"drawer_close_raw": "true"}
        assert any("ящик" in i.message for i in _issues(snap, cash_type)), (
            f"проверка drawer_close не применяется к {cash_type}"
        )


def test_feature_gate_respects_cash_type():
    """Проверка не должна срабатывать на типе без нужной фичи."""
    snap = CashInfoSnapshot(host="h")
    snap.payment_ranks.data = {"payment_ranks_raw": json.dumps({"x": 1})}
    snap.drawer_close.data = {"drawer_close_raw": "true"}

    # pos не объявляет payment_ranks
    assert not any("оплат" in i.message for i in _issues(snap, "pos"))
    # sco3 не объявляет drawer_close
    assert not any("ящик" in i.message for i in _issues(snap, "sco3"))


# ── Сбой проверки виден, а не проглочен ─────────────────────────────────

def test_failing_check_is_logged_not_swallowed(caplog):
    """Молчаливый pass скрывал поломку; теперь она попадает в лог."""
    snap = CashInfoSnapshot(host="h")

    class _Exploding(rules.DiagnosticCheck):
        id = "exploding"

        def applies_to(self, cash_type: str) -> bool:
            return True

        def check(self, snapshot, cash_type):
            raise RuntimeError("сломанная проверка")

    checker = rules.ProblemChecker()
    checker._checks.append(_Exploding())

    with caplog.at_level("WARNING"):
        issues = checker.check(snap, "sco3")

    assert any("exploding" in r.getMessage() for r in caplog.records), (
        "сбой диагностической проверки не попал в лог"
    )
    # Остальные проверки при этом не должны сломаться.
    assert isinstance(issues, list)
