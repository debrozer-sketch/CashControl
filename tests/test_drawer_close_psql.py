"""Разбор результата psql в коллекторе drawer_close.

Регрессия с боевой кассы 172.17.185.1: команда зашивала ``/usr/bin/psql``, а
клиента там нет. Оболочка писала в stderr ``sh: /usr/bin/psql: not found`` —
слова ``error`` в этой строке нет, поэтому проверка ``"error" in stderr``
молчала, выполнение уходило в ветку «не нашлось значение», и в данные
клалось ``drawer_close_error = "retailOnlyDrawerClose не найдена"``. Это ложь:
ключ не искали, инструмента не было. Оператор в разделе «Проблемы» видел
«не удалось получить данные из БД» и не понимал, что делать.

Разбор вынесен в ``interpret``, поэтому все четыре исхода проверяются без
SSH и без боевой кассы.
"""

from __future__ import annotations

from dataclasses import dataclass

import pytest

from cashcontrol.core.info.info_manager import CashInfoSnapshot
from cashcontrol.internal.collectors.drawer_close import (
    KEY_NOT_FOUND_ERROR,
    PSQL_CMD,
    PSQL_NOT_FOUND_ERROR,
    PSQL_NOT_FOUND_MARKER,
    DrawerCloseCollector,
    interpret,
)
from cashcontrol.internal.rules import DrawerCloseCheck


@dataclass
class _Result:
    """Двойник ``CommandResult`` — разбор читает только эти три поля."""

    stdout: str
    stderr: str
    exit_code: int


# ── исход 1: значение получено ───────────────────────────────────────────

def test_value_is_returned_as_is():
    raw, error = interpret(_Result("true", "", 0))
    assert raw == "true"
    assert error is None


def test_value_is_returned_even_with_warning_on_stderr():
    """psql может писать в stderr при успехе (например, о локали).

    Ключ найден — значит проверка выполнена, и придирки к stderr здесь
    быть не должно.
    """
    raw, error = interpret(_Result("false", "psql: warning: extra notice", 0))
    assert raw == "false"
    assert error is None


# ── исход 2: psql на кассе не найден ────────────────────────────────────

def test_psql_missing_is_distinct_from_key_missing():
    """Главный сценарий боевой кассы.

    Метка в stderr и ненулевой код возврата: инструмента нет, ключ не
    искали. Сообщение обязано отличаться от «ключ не найден».
    """
    raw, error = interpret(_Result("", f"sh: {PSQL_NOT_FOUND_MARKER}", 127))

    assert raw is None
    assert error == PSQL_NOT_FOUND_ERROR
    assert error != KEY_NOT_FOUND_ERROR, (
        "исход «нет psql» не отличился от «нет ключа» — оператор получит ложь"
    )


def test_psql_missing_message_says_where_to_look():
    """Сообщение должно подсказывать, куда копать, а не констатировать факт."""
    _, error = interpret(_Result("", PSQL_NOT_FOUND_MARKER, 127))

    assert "psql" in error
    assert "PATH" in error, "не сказано, что искали в PATH"
    assert "/usr/bin" in error, "не назван ни один проверяемый каталог"
    assert "не выполнялась" in error, (
        "не сказано прямо, что проверка не выполнялась"
    )


def test_psql_missing_ignores_leftover_stdout():
    """Даже с мусором в stdout отсутствие инструмента — не «нет ключа»."""
    raw, error = interpret(_Result("noise", PSQL_NOT_FOUND_MARKER, 127))
    assert raw is None
    assert error == PSQL_NOT_FOUND_ERROR


# ── исход 3: psql есть, ключа нет ───────────────────────────────────────

@pytest.mark.parametrize(
    "stdout",
    [
        "",                 # пустой результат SELECT
        "(0 rows)\n",       # psql с -t -A печатает счётчик строк
        "  \n ",
    ],
)
def test_key_not_found_when_psql_succeeded_without_value(stdout):
    raw, error = interpret(_Result(stdout, "", 0))
    assert raw is None
    assert error == KEY_NOT_FOUND_ERROR


# ── исход 4: прочая ошибка ──────────────────────────────────────────────

def test_other_error_is_passed_through():
    raw, error = interpret(
        _Result("", "psql: error: connection refused", 2)
    )
    assert raw is None
    assert error == "psql: error: connection refused"


def test_other_error_without_stderr_falls_back_to_exit_code():
    """psql молчал — текста нет, но код возврата отличить надо."""
    _, error = interpret(_Result("", "", 3))
    assert "3" in error, f"код возврата потерян: {error!r}"


def test_other_error_is_truncated_to_single_line():
    """Многострочный stderr psql не должен разъезжаться по однострочному полю."""
    long_err = "psql: error: could not connect\n" + "detail " * 200
    _, error = interpret(_Result("", long_err, 2))

    assert "\n" not in error
    assert len(error) <= 201, f"ошибка не обрезана: {len(error)} символов"


# ── команда: поиск psql и только чтение ─────────────────────────────────

def test_command_does_not_hardcode_psql_path():
    """Зашитый путь — исходная причина поломки, его не должно остаться.

    ``/usr/bin/psql`` в списке поиска остаётся (это один из проверяемых
    каталогов), но исполняться он не должен: вызов идёт через ``$PSQL``.
    """
    candidates = (
        "/usr/local/bin/psql /usr/bin/psql /usr/local/pgsql/bin/psql "
        "/opt/postgresql/*/bin/psql"
    )
    without_search_list = PSQL_CMD.replace(candidates, "")

    assert "/psql" not in without_search_list, (
        "команда исполняет psql по зашитому пути вместо найденного"
    )
    assert '"$PSQL" -U postgres' in PSQL_CMD


def test_command_searches_path_then_common_dirs():
    assert "command -v psql" in PSQL_CMD
    for directory in (
        "/usr/local/bin",
        "/usr/bin",
        "/usr/local/pgsql/bin",
        "/opt/postgresql/*/bin",
    ):
        assert directory in PSQL_CMD, f"{directory} не проверяется"


def test_command_marks_missing_psql_in_stderr_and_exits_non_zero():
    """Метка и ненулевой код — вместе они и отличают исход от «нет ключа»."""
    assert PSQL_NOT_FOUND_MARKER in PSQL_CMD
    assert ">&2" in PSQL_CMD, "маркер уходит не в stderr"
    assert "exit 127" in PSQL_CMD, "ненулевой код возврата не задан"


def test_command_runs_executable_found_by_search():
    """Найденный путь подставляется через переменную, а не используется как есть.

    Раньше здесь стоял ``exec "$PSQL"``: код возврата принадлежал psql. Теперь
    вывод нужно перехватить, чтобы отличить отказ сокета от успеха по TCP, и
    код берётся из ``RC=$?`` сразу после запуска.
    """
    assert '"$PSQL" -U postgres' in PSQL_CMD, "найденный psql не исполняется"
    assert "OUT=$(" in PSQL_CMD, "вывод psql не перехватывается"


def test_command_is_read_only():
    r"""Проверка читает одно свойство: никакой записи, никаких \dt."""
    lowered = PSQL_CMD.lower()
    assert "select" in lowered
    for forbidden in ("update", "insert", "delete", "drop", "alter", r"\dt"):
        assert forbidden not in lowered, f"{forbidden!r} в команде проверки"


# ── исключение SSH: причина тоже не теряется ───────────────────────────

class _SSH:
    def __init__(self, exc: Exception) -> None:
        self._exc = exc

    async def execute(self, command):
        raise self._exc


class _Session:
    def __init__(self, *, connected: bool = True, exc: Exception | None = None):
        self.host = "172.18.105.97"
        self.ssh_connected = connected
        self.ssh = _SSH(exc or RuntimeError("boom"))


async def test_exception_reaches_error_field():
    info = await DrawerCloseCollector().collect(
        _Session(exc=RuntimeError("SSH разорван"))
    )

    assert info["drawer_close_raw"] is None
    assert "SSH разорван" in str(info["drawer_close_error"])


async def test_no_ssh_connection_reports_its_own_reason():
    info = await DrawerCloseCollector().collect(_Session(connected=False))

    assert info["drawer_close_raw"] is None
    assert info["drawer_close_error"] == "SSH не подключён"


# ── раздел «Проблемы» показывает причину ────────────────────────────────

def _issue(data: dict):
    snap = CashInfoSnapshot(host="h")
    snap.drawer_close.data = data
    return DrawerCloseCheck().check(snap, "pos")


def test_problem_text_contains_psql_reason():
    """Оператор должен видеть «инструмента нет», а не «данные не получены»."""
    issue = _issue(
        {"drawer_close_raw": None, "drawer_close_error": PSQL_NOT_FOUND_ERROR}
    )

    assert issue is not None
    assert issue.severity == "error"
    assert PSQL_NOT_FOUND_ERROR in issue.message, (
        "причина не попала в текст проблемы"
    )
    assert "psql" in issue.message
    assert issue.message != "не удалось получить данные из БД", (
        "текст остался прежним — оператор не узнает причину"
    )


def test_problem_text_contains_key_missing_reason():
    issue = _issue(
        {"drawer_close_raw": None, "drawer_close_error": KEY_NOT_FOUND_ERROR}
    )

    assert KEY_NOT_FOUND_ERROR in issue.message


def test_problem_text_survives_missing_error_field():
    """Причины может не быть вовсе — тогда остаётся прежний текст."""
    issue = _issue({"drawer_close_raw": None})

    assert issue is not None
    assert issue.message == "не удалось получить данные из БД"


def test_value_true_still_reports_original_problem():
    """Правка не должна ломать исходный сценарий retailOnlyDrawerClose=true."""
    issue = _issue({"drawer_close_raw": "true"})

    assert issue is not None
    assert "ящик" in issue.message
