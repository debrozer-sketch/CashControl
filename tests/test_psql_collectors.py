"""Общая часть psql: сокет, откат на TCP, запрет ``-f`` и четыре исхода.

Три файла в ``collectors`` читали одну таблицу по одному принципу, и каждый
ввёл свою копию: ``drawer_close.py`` искал psql, ``payment_ranks.py``
зашивал ``/usr/bin/psql -h 127.0.0.1``, и оба разбирали результат по-своему.
Проверка запускается по кнопке и по TTL, поэтому «работает на моей кассе» здесь
не аргумент: команда обязана быть одинаковой везде, а разбор — различать
четыре исхода, иначе оператор читает «не удалось получить данные» и не знает,
что чинить.

Здесь же запрет на ``-f`` и ``\\i``. Файл ``/home/tc/storage/drawer.sql`` с
боевой кассы — это процедура исправления с ``UPDATE`` внутри; выполнение его
командой проверки писало бы ``retailOnlyDrawerClose='false'`` в базу боевой
кассы при каждом обновлении панели, без участия оператора.
"""

from __future__ import annotations

from dataclasses import dataclass

import pytest

from cashcontrol.core.info.collectors._psql import (
    BOTH_TRANSPORTS_NOTE,
    PSQL_NOT_FOUND_ERROR,
    PSQL_NOT_FOUND_MARKER,
    PSQL_SOCKET_MISS_MARKER,
    TCP_HOST,
    assert_read_only,
    build_read_command,
    interpret,
    read_only_violation,
    used_tcp_fallback,
)
from cashcontrol.internal.collectors import drawer_close, payment_ranks

DRAWER_SQL = "/home/tc/storage/drawer.sql"


@dataclass
class _Result:
    """Двойник ``CommandResult`` — разбор читает только эти три поля."""

    stdout: str
    stderr: str
    exit_code: int


def _result(out: str = "", err: str = "", code: int = 0) -> _Result:
    return _Result(out, err, code)


# ── запрет -f: команда проверки не должна читать файлы ──────────────────

def test_shipped_command_passes_the_guard():
    assert read_only_violation(drawer_close.PSQL_CMD) is None
    assert read_only_violation(payment_ranks.PSQL_CMD) is None


def test_include_variant_is_caught():
    """Фикс дефекта исходника: «nnclude» не ловил \\include —
    выполнение файла проходило guard."""
    broken = drawer_close.PSQL_CMD + r' -c "\include /home/tc/storage/drawer.sql"'
    violation = read_only_violation(broken)
    assert violation is not None, "\\include прошёл guard"
    assert "\\i" in violation


def test_kernel_markers_match_python_side():
    """Константы ядра и Python-стороны совпадают байт в байт."""
    from cashcontrol.core.native import cashcore

    command = cashcore.psql_build_read_command("probe_marker_parity")
    assert PSQL_NOT_FOUND_MARKER in command
    assert PSQL_SOCKET_MISS_MARKER in command
    assert PSQL_NOT_FOUND_ERROR == (
        "psql не найден на кассе: нет в PATH и в /usr/local/bin, /usr/bin, "
        "/usr/local/pgsql/bin, /opt/postgresql/*/bin. Проверка не выполнялась"
    )
    assert BOTH_TRANSPORTS_NOTE in cashcore.psql_interpret(
        2, "", f"{PSQL_SOCKET_MISS_MARKER}\nboom", "k"
    )[1]


def test_python_wrapper_keeps_repr_in_key_error():
    """Текст отказа с {key!r} формирует Python-обёртка (repr-паритет)."""
    with pytest.raises(
        ValueError, match="ключ свойства 'bad key' недопустим"
    ):
        build_read_command("bad key")


@pytest.mark.parametrize(
    ("snippet", "expected"),
    [
        (f" -f {DRAWER_SQL}", "-f"),
        (f" --file={DRAWER_SQL}", "-f"),
        (" -f/tmp/x.sql", "-f"),
        (r" -c \"\\i /home/tc/storage/drawer.sql\"", "\\i"),
        (" -c \"update sales_management_properties set property_value='false'\"",
         "записи в БД"),
    ],
)
def test_guard_catches_file_flag_and_write(snippet, expected):
    """Запрет держится на коде, а не на глазок: подставленный флаг падает."""
    broken = drawer_close.PSQL_CMD + snippet

    violation = read_only_violation(broken)
    assert violation is not None, (
        f"{snippet!r} прошёл проверку — команда сможет выполнить файл с кассы"
    )
    assert expected in violation

    with pytest.raises(ValueError, match="чтением"):
        assert_read_only(broken)


def test_guard_message_explains_why_file_is_forbidden():
    """Текст запрета должен называть причину, иначе его снимают «на всякий случай»."""
    with pytest.raises(ValueError) as excinfo:
        assert_read_only(drawer_close.PSQL_CMD + f" -f {DRAWER_SQL}")

    message = str(excinfo.value)
    assert DRAWER_SQL in message, "не назван файл, ради которого всё и затевалось"
    assert "UPDATE" in message, "не сказано, что внутри файла запись в БД"
    assert "_psql" in message, "не сказано, где объяснение"


def test_build_refuses_to_produce_a_command_that_writes():
    """Даже если ключ подставлен из данных, команда обязана остаться чтением."""
    with pytest.raises(ValueError, match="недопустим"):
        build_read_command("retailOnlyDrawerClose'; update x set y='z")


def test_command_has_no_write_keywords():
    lowered = drawer_close.PSQL_CMD.lower()
    for forbidden in ("update", "insert", "delete", "drop", "alter", "truncate",
                      "grant", r"\dt", r"\i "):
        assert forbidden not in lowered, f"{forbidden!r} в команде проверки"


# ── сокет раньше TCP ────────────────────────────────────────────────────

def test_first_attempt_goes_through_socket_without_host_flag():
    """Рабочая команда оператора идёт без -h, и postgres может не слушать TCP."""
    before_marker = drawer_close.PSQL_CMD.split(PSQL_SOCKET_MISS_MARKER)[0]

    assert f"-h {TCP_HOST}" not in before_marker, (
        "первая попытка идёт по TCP — на кассе без TCP-слушателя она упадёт"
    )
    assert 'OUT=$("$PSQL" -U postgres -d catalog' in before_marker


def test_second_attempt_adds_host_flag():
    after_marker = drawer_close.PSQL_CMD.split(PSQL_SOCKET_MISS_MARKER)[1]
    assert f"-h {TCP_HOST}" in after_marker, "отката на TCP в команде нет"


def test_socket_attempt_discards_its_own_stderr():
    """Иначе отказ сокета попадёт в лог и в «Проблемы» как ошибка проверки."""
    socket_run = drawer_close.PSQL_CMD.split("; RC=$?")[0]
    assert socket_run.rstrip().endswith("2>/dev/null);") or (
        "2>/dev/null" in socket_run
    ), "stderr первой попытки не подавлен"


def test_fallback_marker_is_announced_to_stderr():
    assert (
        f'echo "{PSQL_SOCKET_MISS_MARKER}" >&2' in drawer_close.PSQL_CMD
    ), "переход на TCP не отмечен — его не отличить от настоящей ошибки"


def test_marker_is_not_shown_to_operator_on_success():
    """Успешная проверка с откатом на TCP — не проблема."""
    result = _result("true", PSQL_SOCKET_MISS_MARKER, 0)

    raw, error = interpret(result, "retailOnlyDrawerClose")

    assert raw == "true"
    assert error is None, f"успешная проверка превратилась в ошибку: {error!r}"
    assert PSQL_SOCKET_MISS_MARKER not in (error or "")


def test_used_tcp_fallback_reports_the_transport():
    assert used_tcp_fallback(_result("true", PSQL_SOCKET_MISS_MARKER, 0)) is True
    assert used_tcp_fallback(_result("true", "", 0)) is False


def test_failed_both_attempts_mention_both_transports():
    """Отказ postgres по обоим путям — это отказ базы, а не «не тот способ»."""
    result = _result(
        "",
        f"{PSQL_SOCKET_MISS_MARKER}\n"
        'psql: error: could not connect to server: No such file or directory',
        2,
    )

    raw, error = interpret(result, "retailOnlyDrawerClose")

    assert raw is None
    assert BOTH_TRANSPORTS_NOTE in error, (
        "оператор не узнает, что сокет и TCP уже проверены"
    )
    assert PSQL_SOCKET_MISS_MARKER not in error, (
        f"служебная метка попала в текст для оператора: {error!r}"
    )
    assert "could not connect" in error, "причина psql потеряна"


def test_single_attempt_failure_has_no_socket_note():
    """Без метки перехода отказ пришёл с первой попытки — уточнять нечего."""
    result = _result("", 'psql: error: password authentication failed', 2)

    _, error = interpret(result, "retailOnlyDrawerClose")

    assert "проверены оба подключения" not in error


# ── четыре исхода, разбор без SSH ────────────────────────────────────────

def test_value_is_returned_for_any_key():
    raw, error = interpret(_result('[{"a":1}]'), "paymentTypeRanks")
    assert raw == '[{"a":1}]'
    assert error is None


def test_missing_psql_is_reported_with_lookup_places():
    raw, error = interpret(
        _result("", f"sh: {PSQL_NOT_FOUND_MARKER}", 127), "retailOnlyDrawerClose"
    )

    assert raw is None
    assert error == PSQL_NOT_FOUND_ERROR
    assert error != payment_ranks_interpret_missing_key(), (
        "исход «нет psql» не отличился от «нет ключа»"
    )


def payment_ranks_interpret_missing_key() -> str:
    _, error = interpret(_result("", "", 0), "paymentTypeRanks")
    return error or ""


def test_key_not_found_names_the_key_it_looked_for():
    _, error = interpret(_result("", "", 0), "paymentTypeRanks")
    assert error == "paymentTypeRanks не найдена"

    _, drawer_error = interpret(_result("", "", 0), "retailOnlyDrawerClose")
    assert drawer_error == "retailOnlyDrawerClose не найдена"


def test_markers_are_cut_out_of_the_error_text():
    """Служебный токен в тексте для оператора — шум, а не причина."""
    result = _result("", f"{PSQL_SOCKET_MISS_MARKER}\npsql: error: boom", 2)
    _, error = interpret(result, "retailOnlyDrawerClose")
    assert PSQL_SOCKET_MISS_MARKER not in error
    assert "psql: error: boom" in error
    assert BOTH_TRANSPORTS_NOTE in error


# ── payment_ranks догнал drawer_close ────────────────────────────────────

def test_payment_ranks_uses_the_shared_command_builder():
    """Своя копия команды — это и есть рассинхрон: зашитый путь и -h 127.0.0.1."""
    assert "command -v psql" in payment_ranks.PSQL_CMD
    assert "/usr/bin/psql " not in payment_ranks.PSQL_CMD.replace(
        "/usr/local/bin/psql /usr/bin/psql", ""
    ), "payment_ranks исполняет psql по зашитому пути"
    assert f"'{payment_ranks.PROPERTY_KEY}'" in payment_ranks.PSQL_CMD
    assert f"'{drawer_close.PROPERTY_KEY}'" not in payment_ranks.PSQL_CMD


def test_both_commands_share_the_socket_first_logic():
    marker = PSQL_SOCKET_MISS_MARKER
    for name, command in (
        ("drawer_close", drawer_close.PSQL_CMD),
        ("payment_ranks", payment_ranks.PSQL_CMD),
    ):
        head = command.split(marker)[0]
        assert f"-h {TCP_HOST}" not in head, (
            f"{name}: первая попытка идёт по TCP вместо сокета"
        )
        assert f"-h {TCP_HOST}" in command.split(marker)[1], (
            f"{name}: нет отката на TCP"
        )


class _SSH:
    def __init__(self, result: _Result | None = None, exc: Exception | None = None):
        self._result = result or _Result("", "", 0)
        self._exc = exc
        self.commands: list[str] = []

    async def execute(self, command, timeout: float = 30.0):
        self.commands.append(command)
        if self._exc is not None:
            raise self._exc
        return self._result


class _Session:
    def __init__(self, ssh: _SSH, *, connected: bool = True) -> None:
        self.host = "172.18.105.97"
        self.ssh_connected = connected
        self.ssh = ssh
        self.cash_type = "sco3"
        self.session_id = "s1"


async def test_payment_ranks_distinguishes_missing_psql_from_missing_key():
    """Главный сценарий: устаревшая команда отдавала «не найдена» всегда."""
    ssh = _SSH(_result("", f"sh: {PSQL_NOT_FOUND_MARKER}", 127))
    info = await payment_ranks.PaymentRanksCollector().collect(_Session(ssh))

    assert info["payment_ranks_raw"] is None
    assert info["payment_ranks_error"] == PSQL_NOT_FOUND_ERROR
    assert info["payment_ranks_error"] != "paymentTypeRanks не найдена", (
        "исход «нет psql» не отличился от «нет ключа» — оператор получит ложь"
    )


async def test_payment_ranks_reports_value():
    ssh = _SSH(_result('[{"paymentTypesRanks": [1, 2]}]'))
    info = await payment_ranks.PaymentRanksCollector().collect(_Session(ssh))

    assert info["payment_ranks_error"] is None
    assert info["payment_ranks_raw"] == '[{"paymentTypesRanks": [1, 2]}]'
    assert ssh.commands == [payment_ranks.PSQL_CMD]


async def test_payment_ranks_keeps_socket_attempt_out_of_the_result():
    """Отказ сокета при успешном TCP — не ошибка."""
    ssh = _SSH(_result("true", PSQL_SOCKET_MISS_MARKER, 0))
    info = await payment_ranks.PaymentRanksCollector().collect(_Session(ssh))

    assert info["payment_ranks_error"] is None
    assert info["payment_ranks_raw"] == "true"


async def test_payment_ranks_ssh_failure_keeps_its_reason():
    ssh = _SSH(exc=RuntimeError("SSH разорван"))
    info = await payment_ranks.PaymentRanksCollector().collect(_Session(ssh))

    assert "SSH разорван" in str(info["payment_ranks_error"])


async def test_payment_ranks_skipped_without_feature():
    class _NoFeature(_Session):
        def __init__(self, ssh):
            super().__init__(ssh)
            self.cash_type = "pos"

    info = await payment_ranks.PaymentRanksCollector().collect(_NoFeature(_SSH()))

    assert info["payment_ranks_skipped"] == "1"
    assert info["payment_ranks_error"] is None


def test_payment_ranks_problem_text_carries_the_reason():
    from cashcontrol.core.info.info_manager import CashInfoSnapshot
    from cashcontrol.internal.rules import PaymentRanksCheck

    snap = CashInfoSnapshot(host="h")
    snap.payment_ranks.data = {
        "payment_ranks_raw": None,
        "payment_ranks_error": PSQL_NOT_FOUND_ERROR,
    }

    issue = PaymentRanksCheck().check(snap, "sco3")

    assert issue is not None
    assert PSQL_NOT_FOUND_ERROR in issue.message, (
        "причина не попала в текст проблемы"
    )
