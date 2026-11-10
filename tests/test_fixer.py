"""Пишущая дорожка: план без записи, успех только по прочитанному обратно.

Коллекторы безопасны тем, что ничего не меняют, и потому их можно гонять по
TTL и по кнопке «Обнов��ить». Здесь opposite: дорожка пишет в базу боевой кассы,
и цена ошибки другая — не пустая секция, а отключённая на кассе проверка
денежного ящика. Поэтому в модуле заявлены правила, и каждое проверяется
отдельно, без SSH и без кассы:

- ``plan()`` не пишет ничего, а только строит SQL: решение о записи принимает
  оператор, а не таймер;
- ``plan()`` возвращает ``None`` и когда менять нечего, и когда значение не
  прочиталось, — эти два случая нельзя смешивать, иначе оператор увидит
  «исправление», которого не будет;
- ``apply()`` объявляет успех по прочитанному значению, а не по коду возврата;
- неудачная запись не повторяется молча;
- ``rollback()`` подтверждает возврат тоже чтением.

Всё это проверяется на двойниках сессии. Ни одного обращения к сети: ответ на
команду задан заранее и выбирается по её содержимому, поэтому по журналу вызовов
видно и что запись была ровно одна, и что подтверждение пришло чтением после
записи, а не до.
"""

from __future__ import annotations

import asyncio
from dataclasses import dataclass

import pytest

from cashcontrol.core.info.collectors._psql import (
    PSQL_NOT_FOUND_MARKER,
    read_only_violation,
)
from cashcontrol.core.session_interface import ExecResult
from cashcontrol.internal.fixer import (
    FIXES,
    DrawerCloseFix,
    Fix,
    FixResult,
    get_fix,
)

HOST = "172.17.185.1"
KEY = "retailOnlyDrawerClose"


@dataclass
class _Result:
    """Двойник ``ExecResult`` — чтение разбирает только эти три поля."""

    stdout: str = ""
    stderr: str = ""
    exit_code: int = 0


@dataclass
class _WriteResult:
    """Результат записи.

    Имена кодов в проекте разные, и это не опечатка теста: ``CashSession.exec``
    отдаёт ``ExecResult`` с полем ``exit_code``, а ``fixer`` читает
    ``returncode`` — имя из ``subprocess``. Оба поля несут одно значение, чтобы
    тесты не зависели от того, какое имя читает код, и при этом проверяли обе
    ветки: отказ по коду возврата и подтверждение чтением.
    """

    code: int
    stdout: str = ""
    stderr: str = ""

    @property
    def exit_code(self) -> int:
        return self.code

    @property
    def returncode(self) -> int:
        return self.code


def _ok(value: str) -> _Result:
    """Касса ответила значением свойства."""
    return _Result(stdout=f"{value}\n")


def _no_rows() -> _Result:
    """psql отработал, строки нет — так выглядит «свойства в таблице нет»."""
    return _Result(stdout="(0 rows)\n")


def _no_psql() -> _Result:
    return _Result(stderr=f"sh: {PSQL_NOT_FOUND_MARKER}", exit_code=127)


def _failed() -> _Result:
    return _Result(stderr="psql: error: could not connect to server", exit_code=2)


def _is_write(command: str) -> bool:
    """Запись от чтения отличает только текст самой команды."""
    return "UPDATE" in command


class _Session:
    """Касса без сети: SELECT отвечает заранее заданным, UPDATE — кодом.

    ``reads`` — очередь ответов на чтение, по одному на SELECT. Последний
    повторяется: иначе нельзя отличить «кассу прочитали второй раз» от
    «сценарий исчерпан», а повторное чтение здесь и есть часть проверяемого
    поведения (подтверждение после записи).
    """

    def __init__(self, *, reads=None, write: _WriteResult | None = None) -> None:
        self.host = HOST
        self._reads = list(reads) if reads else [_ok("true")]
        self._write = write if write is not None else _WriteResult(0)
        self.commands: list[str] = []
        self.writes: list[str] = []
        self.reads: list[str] = []

    async def exec(self, command: str, timeout: float = 30.0) -> _Result | _WriteResult:
        self.commands.append(command)
        if _is_write(command):
            self.writes.append(command)
            return self._write
        self.reads.append(command)
        if len(self._reads) > 1:
            return self._reads.pop(0)
        return self._reads[0]

    async def run(self, command: str, timeout: float = 30.0):
        result = await self.exec(command)
        return result.exit_code, result.stdout, result.stderr


@pytest.fixture
def fix() -> DrawerCloseFix:
    return DrawerCloseFix()


# ── plan(): решение оператора, а не таймера ──────────────────────────────

@pytest.mark.parametrize("value", ["false", "FALSE", "0", "1", "да", "tr ue"])
async def test_plan_is_none_when_there_is_nothing_to_fix(fix, value):
    """Показать план «true → false» при значении false — враньё в интерфейсе.

    Оператор нажимает «Исправить» и ждёт, что что-то изменится. Повторная
    запись была бы идемпотентной, но обещать изменение, которого не будет,
    нельзя.
    """
    session = _Session(reads=[_ok(value)])

    assert await fix.plan(session) is None
    assert session.writes == [], "план пишет на кассу"


@pytest.mark.parametrize(
    "result",
    [_no_rows(), _no_psql(), _failed()],
    ids=["no_rows", "no_psql", "connect_failed"],
)
async def test_plan_is_none_when_the_value_was_not_read(fix, result):
    """Не прочиталось — значит неизвестно, что сейчас стоит, а значит и что менять.

    Отличие от предыдущего случая принципиальное: там свойство исправно и уже
    в нужном состоянии, здесь про него ничего не известно. Оба исхода
    обязаны давать ``None``, иначе исправление выполнит запись поверх
    неизвестного значения.
    """
    session = _Session(reads=[result])

    assert await fix.plan(session) is None
    assert session.writes == [], "план пишет на кассу при непрочитанном значении"


async def test_plan_never_sends_a_write(fix):
    """Ключевое свойство дорожки: план только строит SQL.

    Проверяется не текстом плана, а журналом отправленных команд: SQL записи
    лежит в плане по назначению, но на кассу уйти не должен ни один UPDATE.
    """
    session = _Session(reads=[_ok("true")])

    plan = await fix.plan(session)

    assert plan is not None
    assert "UPDATE" in plan.sql, "план не содержит записи — проверять тут нечего"
    assert session.writes == [], "на кассу ушла запись при построении плана"
    for command in session.commands:
        assert read_only_violation(command) is None, (
            f"план отправил команду не только на чтение: {command!r}"
        )


async def test_plan_shows_exactly_the_one_property_that_changes(fix):
    """Оператор должен видеть, куда именно пойдёт запись, до того как нажать."""
    session = _Session(reads=[_ok("true")])

    plan = await fix.plan(session)

    assert plan.fix_id == "drawer_close"
    assert plan.before == "true"
    assert plan.after == "false"
    assert KEY in plan.sql
    assert "sales_management_properties" in plan.sql
    assert "UPDATE" in plan.sql
    assert "property_value IS DISTINCT FROM 'false'" in plan.sql, (
        "повтор записи не будет пустым — кнопку можно нажать дважды"
    )


async def test_plan_keeps_the_value_exactly_as_it_was_read(fix):
    """Сравнение регистронезависимое, а показываемое значение — настоящее.

    В базе может лежать ``TRUE``. План, показавший ``true → false``, соврал бы
    о том, что именно сейчас стоит, и подорвал бы доверие к цифре рядом с
    кнопкой, которая пишет в боевую базу.
    """
    session = _Session(reads=[_ok("TRUE")])

    plan = await fix.plan(session)

    assert plan is not None
    assert plan.before == "TRUE", "план подменил прочитанное значение своим"
    assert plan.after == "false"


def test_plan_summary_is_one_readable_line():
    """Сводка идёт в интерфейс: перевод строки там разъезжается по вёрстке."""
    from cashcontrol.internal.fixer import FixPlan

    plan = FixPlan(
        fix_id="drawer_close",
        title="Денежный ящик",
        before="true",
        after="false",
        sql="UPDATE ...",
    )

    assert plan.summary() == "Денежный ящик: true → false"
    assert "\n" not in plan.summary()


async def test_plan_of_a_working_property_sends_one_read_and_nothing_else(fix):
    """Один SELECT на план: лишние обращения к кассе только замедляют кнопку."""
    session = _Session(reads=[_ok("true")])

    await fix.plan(session)

    assert len(session.reads) == 1
    assert session.writes == []


# ── apply(): успех объявляется по факту ─────────────────────────────────

async def test_apply_succeeds_only_after_reading_the_new_value_back(fix):
    """Главный сценарий: запись, затем чтение, и только потом applied=True.

    Код возврата psql в успешном случае ничего не доказывает: та же команда с
    тем же кодом завершается, когда доступ к базе закрыт. Единственное
    доказательство — значение на кассе после записи.
    """
    session = _Session(reads=[_ok("true"), _ok("false")])

    result = await fix.apply(session)

    assert result.applied is True
    assert result.before == "true"
    assert result.after == "false"
    assert result.changed is True
    assert len(session.writes) == 1
    # Подтверждение обязано идти после записи: чтение до записи подтверждает
    # старое значение и ничего не доказывает.
    assert [_is_write(c) for c in session.commands] == [False, True, False]


async def test_apply_reports_a_write_that_did_not_run(fix):
    """psql не отработал — запись не состоялась, даже если чтение это не видно.

    Код возврата обязан быть виден в результате и в журнале: оператор должен
    отличить «доступ к базе закрыт» от «запись прошла, но не подтвердилась»,
    иначе он будет искать не там.
    """
    session = _Session(
        reads=[_ok("true"), _ok("true")],
        write=_WriteResult(1, stderr="psql: error: permission denied"),
    )

    result = await fix.apply(session)

    assert result.applied is False
    assert "запись не выполнена" in result.message, (
        f"причина отказа потеряна: {result.message!r}"
    )
    assert result.after == "true", "журнал должен сохранить, что осталось на кассе"
    assert result.changed is False


async def test_apply_reports_a_value_it_could_not_read_back(fix):
    """Запись отправлена, подтверждения нет — успехом это не называется.

    Именно этот случай отличает «проверили» от «записали»: если бы код
    возврата был достаточным основанием, интерфейс показал бы «исправлено» на
    кассе, где запись не прошла.
    """
    session = _Session(reads=[_ok("true"), _no_rows()])

    result = await fix.apply(session)

    assert result.applied is False
    assert "прочитать не удалось" in result.message, (
        f"непрочитанное значение не названо причиной: {result.message!r}"
    )
    assert result.after == "", "при отсутствии значения подставлять нечего"
    assert len(session.writes) == 1


async def test_apply_reports_a_value_that_did_not_change(fix):
    """psql отработал, код нулевой, а на кассе то же самое значение.

    Бывает при отказе на уровне строки (нет прав, триггер откатил запись) либо
    когда значение меняли мимо приложения. Сообщение обязано называть то, что
    осталось, иначе оператор ищет причину в записи, а она не виновата.
    """
    session = _Session(reads=[_ok("true"), _ok("true")])

    result = await fix.apply(session)

    assert result.applied is False
    assert "не изменилось" in result.message, (
        f"неизменность значения не названа причиной: {result.message!r}"
    )
    assert result.after == "true"
    assert len(session.writes) == 1


async def test_apply_accepts_a_confirmation_written_in_another_case(fix):
    """Подтверждение сверяется без учёта регистра: касса может вернуть FALSE."""
    session = _Session(reads=[_ok("true"), _ok("FALSE")])

    result = await fix.apply(session)

    assert result.applied is True, (
        f"регистр значения не должен мешать подтверждению: {result.message!r}"
    )
    assert result.after == "FALSE", "в результат идёт то, что реально на кассе"


@pytest.mark.parametrize(
    ("name", "session_kwargs"),
    [
        (
            "write_failed",
            {
                "reads": [_ok("true"), _ok("true")],
                "write": _WriteResult(1, stderr="psql: error: permission denied"),
            },
        ),
        ("read_back_failed", {"reads": [_ok("true"), _no_rows()]}),
        ("value_unchanged", {"reads": [_ok("true"), _ok("true")]}),
        ("value_is_something_else", {"reads": [_ok("true"), _ok("да")]}),
    ],
    ids=lambda x: x if isinstance(x, str) else None,
)
async def test_failed_apply_never_writes_twice(fix, name, session_kwargs):
    """Молчаливый повтор записи опаснее отказа.

    Повтор здесь меняет не больше (условие ``<>``), но он же означает, что код
    не заметил собственный отказ и будет повторяться при каждом нажатии, то
    есть писать в боевую базу пока оператор не разберётся. Проверяется счётчик
    записанных команд, а не текст результата.
    """
    session = _Session(**session_kwargs)

    result = await fix.apply(session)

    assert result.applied is False, f"сценарий {name}: неожиданный успех"
    assert len(session.writes) == 1, (
        f"сценарий {name}: запись повторена после отказа"
    )


async def test_apply_on_an_already_fixed_register_writes_nothing(fix):
    """Повторное нажатие «Исправить» не пишет в кассу второй раз.

    Это и есть заявленная идемпотентность на уровне дорожки: план пустой, а
    оператор получает честный отказ вместо молчаливой записи того же значения.
    """
    session = _Session(reads=[_ok("false")])

    result = await fix.apply(session)

    assert result.applied is False
    assert "нечего" in result.message
    assert session.writes == []


async def test_apply_does_not_write_when_the_value_cannot_be_read(fix):
    """Непрочитанное значение — не повод писать наугад."""
    session = _Session(reads=[_no_rows()])

    result = await fix.apply(session)

    assert result.applied is False
    assert session.writes == []
    assert result.before == "" and result.after == ""


async def test_no_op_result_keeps_the_value_it_actually_read(fix):
    """Даже в отказе результат должен нести то, что на кассе.

    Пустые ``before`` и ``after`` при читаемой кассе заставят интерфейс
    показать пустые стрелки, и оператор решит, что свойство отсутствует.
    """
    session = _Session(reads=[_ok("false")])

    result = await fix.apply(session)

    assert result.before == "false"
    assert result.after == "false"
    assert result.changed is False


@pytest.mark.parametrize(
    ("applied", "before", "after", "expected"),
    [
        (True, "true", "false", True),
        (True, "true", "true", False),   # запись прошла, но значение то же
        (False, "true", "false", False),  # подтверждения не было
        (False, "true", "true", False),
    ],
)
def test_changed_means_applied_and_actually_moved(applied, before, after, expected):
    """``changed`` — это про значение, а не про намерение.

    Ошибка в этом свойстве выглядит как сообщение «ящик исправлен» у
    оператора, на руках у которого ящик по-прежнему открывается.
    """
    result = FixResult(
        fix_id="drawer_close",
        applied=applied,
        before=before,
        after=after,
        message="",
    )

    assert result.changed is expected


async def test_failed_write_is_named_as_a_failed_write_by_the_real_result(fix):
    """Отказ по коду должен называть себя отказом, а не «значение не изменилось».

    Здесь результат записи — не двойник, а настоящий ``ExecResult`` из
    ``session_interface``, то есть ровно то, что вернёт ``CashSession.exec``
    при таймауте или обрыве: ``exit_code=-1`` и никакого ``returncode``.
    Ошибка сейчас не ложная — applied=False, отказ честный, но назван неверно:
    оператора отправляют искать причину в записи, которой не было.
    """
    session = _Session(
        reads=[_ok("true"), _ok("true")],
        write=ExecResult(-1, "", "Command timed out"),
    )

    result = await fix.apply(session)

    assert result.applied is False
    assert "запись не выполнена" in result.message, (
        f"отказ по коду возврата назван иначе: {result.message!r}"
    )


# ── журнал: запись отличается от чтения ─────────────────────────────────
async def test_plan_alone_is_not_logged_as_a_write(fix, caplog):
    """Показ плана не должен попадать в журнал как изменение кассы.

    Журнал читают через месяц, чтобы понять, кто и когда менял боевую кассу.
    Если туда попадает каждое открытие плана, запись перестаёт отличаться от
    просмотра — это тот же класс ошибки, что был с drawer.sql из панели.
    """
    with caplog.at_level("WARNING", logger="cashcontrol"):
        await fix.plan(_Session(reads=[_ok("true")]))

    assert not [r for r in caplog.records if "ИСПРАВЛЕНИЕ" in r.getMessage()], (
        "план без записи попал в журнал как исправление"
    )


async def test_apply_logs_the_write_with_the_host_and_both_values(fix, caplog):
    """Запись обязана остаться в журнале вместе с хостом и обоими значениями.

    Без значения «было» откат невозможен, а без значения «стало» нельзя
    доказать, что запись сработала.
    """
    session = _Session(reads=[_ok("true"), _ok("false")])

    with caplog.at_level("WARNING", logger="cashcontrol"):
        await fix.apply(session)

    writes = [r.getMessage() for r in caplog.records if "ИСПРАВЛЕНИЕ" in r.getMessage()]
    assert writes, "запись на кассу не попала в журнал"
    assert any(HOST in m and "true" in m and "false" in m for m in writes), (
        f"в журнале нет хоста и значений: {writes!r}"
    )


async def test_failed_apply_is_logged_as_an_error_with_the_code(fix, caplog):
    """Отказ обязан остаться в журнале: по нему видно, что кассу трогали."""
    session = _Session(
        reads=[_ok("true"), _ok("true")],
        write=_WriteResult(1, stderr="psql: error: permission denied"),
    )

    with caplog.at_level("ERROR", logger="cashcontrol"):
        await fix.apply(session)

    errors = [r.getMessage() for r in caplog.records if "НЕ" in r.getMessage()]
    assert errors, "отказ записи не попал в журнал"
    assert any(HOST in m and "1" in m for m in errors), (
        f"в журнале нет хоста и кода возврата: {errors!r}"
    )


# ── rollback: откат тоже подтверждается чтением ──────────────────────────

async def test_rollback_writes_the_previous_value(fix):
    """Возврат идёт тем же точечным путём, что и исправление."""
    session = _Session(reads=[_ok("true")])

    await fix.rollback(session, "true")

    assert len(session.writes) == 1
    assert f"'{KEY}'" in session.writes[0]
    assert "property_value = 'true'" in session.writes[0]
    assert "property_value IS DISTINCT FROM 'true'" in session.writes[0], (
        "повторный откат снова запишет то же значение"
    )


async def test_rollback_confirms_only_by_reading_the_value_back(fix):
    """Подтверждённый откат — это прочитанное совпадение, а не только код 0."""
    session = _Session(reads=[_ok("true")])

    result = await fix.rollback(session, "true")

    assert result.applied is True
    assert result.after == "true"
    assert "возвращено true" in result.message
    # before и after совпадают намеренно: изменение одно и то же откатили.
    assert result.changed is False


async def test_rollback_reports_a_value_that_differs(fix):
    """Не подтверждённый откат обязан сказать, что осталось на кассе."""
    session = _Session(reads=[_ok("false")])

    result = await fix.rollback(session, "true")

    assert result.applied is False
    assert "не подтверждён" in result.message
    assert result.after == "false"
    assert result.before == "true"


async def test_rollback_reports_a_value_it_could_not_read(fix):
    """Неподтверждённый откат хуже явной неудачи, а не лучше неё."""
    session = _Session(reads=[_no_rows()])

    result = await fix.rollback(session, "true")

    assert result.applied is False
    assert "не подтверждён" in result.message


async def test_rollback_refuses_a_value_it_cannot_write_safely(fix):
    """Значение отката приходит с кассы, поэтому проверяется и здесь.

    Тот же отказ, что и у ``build_write_command``: кавычка или пробел в
    прочитанном значении не пишутся. Побочный эффект правильной защиты —
    вернуть значение, которое база уже содержит, но которое не проходит
    безопасный набор, нельзя. Отказ явный, и это лучше тихой записи.
    """
    session = _Session(reads=[_ok("true")])

    with pytest.raises(ValueError, match="значение"):
        await fix.rollback(session, 'true" ; rm -rf /')

    assert session.writes == [], "запись ушла с непроверенным значением"


async def test_rollback_does_not_call_a_failed_command_done(fix):
    """Здесь цена выше: applied=True на невыполненной записи — ложь в журнале.

    Настоящий ``ExecResult`` с ``exit_code=127`` и меткой «psql не найден» —
    это самая частая неудача отката на боевой кассе. Значение при этом
    совпадает с возвращаемым, потому что запись не меняла ничего, а проверять
    нечего: код возврата для отката не смотрится вовсе.
    """
    session = _Session(
        reads=[_ok("true")],
        write=ExecResult(127, "", f"sh: {PSQL_NOT_FOUND_MARKER}"),
    )

    result = await fix.rollback(session, "true")

    assert result.applied is False, (
        f"команда вернула {127}, а откат объявлен выполненным: {result.message!r}"
    )


# ── реестр: get_fix ─────────────────────────────────────────────────────

def test_get_fix_finds_the_drawer_close_fix():
    fix = get_fix("drawer_close")

    assert isinstance(fix, DrawerCloseFix)


@pytest.mark.parametrize(
    "fix_id",
    ["", "drawer", "drawer_close ", "DRAWER_CLOSE", "drawer-close", "unknown"],
)
def test_get_fix_returns_none_for_an_unknown_id(fix_id):
    """Молчаливый None на опечатке хуже исключения.

    Идентификатор приходит из интерфейса и из сохранённых настроек. Если
    поиск вернёт ``None``, вызывающий обязан это показать, иначе оператор
    нажмёт «Исправить» и не получит ни ошибки, ни изменения.
    """
    assert get_fix(fix_id) is None


def test_registered_fixes_have_unique_ids():
    """``get_fix`` возвращает первое совпадение, второй придумать не дадут."""
    ids = [f.id for f in FIXES]

    assert FIXES, "реестр исправлений пуст"
    assert len(ids) == len(set(ids)), f"повторяющиеся идентификаторы: {ids!r}"


def test_registered_fixes_are_identified():
    """Забытый ``id`` делает исправление ненаходимым, а ``title`` — безымянным.

    Значения по умолчанию у ``Fix`` одинаковы у всех, поэтому «не забыл ли
    автор про идентификатор» проверяется здесь, а не при первом обращении
    оператора.
    """
    for f in FIXES:
        assert f.id != Fix.id, f"{type(f).__name__}: идентификатор не задан"
        assert f.title != Fix.title, f"{type(f).__name__}: заголовок не задан"
        assert callable(f.plan) and callable(f.apply)


def test_fix_without_a_plan_cannot_be_created():
    """Абстрактность — тоже контракт: половина исправления не должна работать."""
    with pytest.raises(TypeError):
        Fix()  # type: ignore[abstract]


# ── Кнопка «Исправить» у проблемы ────────────────────────────────────────
#
# Кнопка принадлежит не интерфейсу, а проверке: рисуется только когда у
# проверки есть исправление в реестре, и отдаёт его идентификатор, а не
# подпись. Иначе кнопка была бы у всех строк подряд, и у «Банк /
# EnableUSB=1» нажималась бы кнопка, которой нечего делать.


def _panel_with_problems(qapp, issues):
    from cashcontrol.gui.widgets.info_section_widget import ProblemListWidget

    panel = ProblemListWidget("Проблемы")
    for section, message, check_id in issues:
        panel.add_problem(section, message, "warning", check_id)
    return panel


def _buttons(panel):
    from qfluentwidgets import PushButton

    return panel.findChildren(PushButton)


def test_button_appears_only_where_a_fix_exists(qapp):
    panel = _panel_with_problems(
        qapp,
        [
            ("Денежный ящик", "возможна ошибка Закройте денежный ящик", "drawer_close"),
            ("Банк", "EnableUSB=1", "bank_usb_mode"),
        ],
    )
    assert [b.text() for b in _buttons(panel)] == ["Исправить"], (
        "кнопка должна быть только у денежного ящика: у проверки банка "
        "исправления нет, и нажимать было бы нечего"
    )


def test_button_reports_the_fix_id_not_the_label(qapp):
    """В реестр идёт идентификатор проверки.

    Подпись «Денежный ящик» для сопоставления с исправлением не годится:
    она меняется вместе с формулировками и ничего не значит в коде.
    """
    from cashcontrol.internal.fixer import get_fix

    panel = _panel_with_problems(qapp, [("Денежный ящик", "текст", "drawer_close")])
    seen: list[str] = []
    panel.fix_requested.connect(seen.append)

    _buttons(panel)[0].click()

    assert seen == ["drawer_close"]
    assert get_fix(seen[0]) is not None


def test_problem_without_check_id_has_no_button(qapp):
    """Правило из TOML или проверка без идентификатора: кнопки нет.

    Иначе панель нарисовала бы кнопку, нажатие на которую не найдёт
    исправления и тихо ничего не сделает.
    """
    panel = _panel_with_problems(qapp, [("Что-то", "текст", "")])
    assert _buttons(panel) == []


def test_button_uses_the_chip_token(qapp):
    """Размер кнопки живёт в токенах, а не в магическом числе виджета."""
    from cashcontrol.gui.theme_helper import control_size

    panel = _panel_with_problems(qapp, [("Денежный ящик", "текст", "drawer_close")])
    assert _buttons(panel)[0].height() == control_size("chip")
    assert control_size("chip") < control_size("compact"), (
        "кнопка у строки с текстом должна быть ниже кнопки в панели"
    )


# ── DNS: две строки одной транзакцией ────────────────────────────────────
#
# Правка DNS идёт в базу кассы, а не в /etc/resolv.conf: файл переписывает
# udev при событиях сети, и запись в него не пережила бы ни перезагрузку, ни
# переподключение сети — панель показала бы «исправлено», а проблема вернулась
# бы сама.


class _DB:
    """Касса с таблицей свойств: отвечает по ключу, а не по очереди.

    Два ключа читаются вместе, и очередь ответов в этом случае читается
    невнятно: непонятно, чей ответ к какому SELECT. Здесь ключ вытаскивается
    прямо из команды, поэтому «DNS1 вернул пусто, DNS2 вернул пусто» читается
    буквально.
    """

    def __init__(self, values: dict[str, str], write_code: int = 0) -> None:
        self.host = HOST
        self.values = dict(values)
        self.write_code = write_code
        self.writes: list[str] = []

    async def exec(self, command: str) -> _Result:
        if "UPDATE" in command:
            self.writes.append(command)
            return _Result(exit_code=self.write_code)
        for key, value in self.values.items():
            if f"'{key}'" in command:
                return _Result(stdout=f"{value}\n")
        return _no_rows()


def _dns_fix():
    from cashcontrol.internal.fixer import DNSFix

    return DNSFix()


def test_dns_plan_is_none_when_both_keys_already_hold_the_target():
    """Плана «DNS1 → 77.88.8.8» при том же значении быть не должно."""
    fix = _dns_fix()
    db = _DB({"DNS1": fix.TARGET_VALUES["DNS1"], "DNS2": fix.TARGET_VALUES["DNS2"]})
    assert asyncio.run(fix.plan(db)) is None


def test_dns_plan_writes_both_keys_in_one_transaction():
    """Обе строки одной транзакцией — иначе касса останется с половиной.

    Раздельные команды не сообщают о промежуточном состоянии: первая прошла,
    вторая нет, и оператор видит успех одной из двух.
    """
    fix = _dns_fix()
    db = _DB({"DNS1": "", "DNS2": ""})
    plan = asyncio.run(fix.plan(db))

    assert plan is not None
    assert db.writes == [], "plan() не должен писать"
    assert "BEGIN;" in plan.sql
    assert plan.sql.count("COMMIT;") == 1
    assert plan.sql.count("UPDATE") == 2
    for key, value in fix.TARGET_VALUES.items():
        assert f"'{key}'" in plan.sql
        assert f"SET property_value = '{value}'" in plan.sql


def test_dns_apply_writes_once_and_confirms_both_keys():
    """Запись одна, а успех объявляется по прочитанному, а не по коду."""
    fix = _dns_fix()
    db = _DB({"DNS1": "", "DNS2": ""})

    # Касса сначала пустая, а UPDATE переводит ключи в нужные значения.
    def _exec_factory(state: dict[str, str]):
        async def _exec(command: str):
            if "UPDATE" in command:
                db.writes.append(command)
                db.values = dict(state)
                return _Result(exit_code=0)
            for key, value in db.values.items():
                if f"'{key}'" in command:
                    return _Result(stdout=f"{value}\n")
            return _no_rows()

        return _exec

    db.exec = _exec_factory(fix.TARGET_VALUES)
    result = asyncio.run(fix.apply(db))

    assert len(db.writes) == 1, "запись должна быть одна, а не по команде на ключ"
    assert result.applied is True
    for key, value in fix.TARGET_VALUES.items():
        assert f"{key}={value}" in result.after


def test_dns_apply_on_a_fixed_register_writes_nothing():
    """Повторное нажатие не пишет: план пуст, а значит и записи нет.

    Проверка успеха читает оба ключа, и без этого стоп-фактора повторное
    нажатие отправило бы UPDATE на кассу, которой это уже не нужно.
    """
    fix = _dns_fix()
    db = _DB(dict(fix.TARGET_VALUES))

    result = asyncio.run(fix.apply(db))

    assert db.writes == []
    assert result.applied is False
    assert "нечего" in result.message


def test_dns_apply_refuses_success_when_one_key_differs():
    """Подтверждается только полное совпадение, а не «хотя бы один ключ»."""
    fix = _dns_fix()
    db = _DB({"DNS1": "", "DNS2": ""})
    partial = dict(fix.TARGET_VALUES)
    partial["DNS2"] = ""

    async def _exec(command: str):
        if "UPDATE" in command:
            db.writes.append(command)
            db.values = partial
            return _Result(exit_code=0)
        for key, value in db.values.items():
            if f"'{key}'" in command:
                return _Result(stdout=f"{value}\n")
        return _no_rows()

    db.exec = _exec
    result = asyncio.run(fix.apply(db))

    assert result.applied is False
    assert "DNS2" in result.message, "в сообщении должно быть имя расходящегося ключа"


def test_dns_rollback_skips_empty_previous_values():
    """Прежние значения NULL возвращать нечем.

    На кассе ключи DNS1/DNS2 до правки NULL, поэтому откат обязан вернуть
    «ничего», а не слать UPDATE с пустой строкой.
    """
    fix = _dns_fix()
    db = _DB({"DNS1": "10.0.0.1", "DNS2": ""})
    result = asyncio.run(fix.rollback(db, {"DNS1": "", "DNS2": ""}))
    assert db.writes == []
    assert result.applied is True


# ── Когда правка вступает в силу ─────────────────────────────────────────
#
# «Записано» и «вступило в силу» — разные вещи. Проверено на 172.18.105.97:
# после записи ключей DNS1/DNS2 /etc/resolv.conf не меняется, значения
# подхватываются кассой только при загрузке. Без оговорки в диалоге оператор
# увидит «исправлено» и будет считать, что резолвер уже сменился.


def test_dns_plan_carries_the_reboot_notice():
    fix = _dns_fix()
    db = _DB({"DNS1": "", "DNS2": ""})
    plan = asyncio.run(fix.plan(db))
    assert plan is not None
    assert plan.effect, "у DNS-правки пометка о перезагрузке обязана быть"
    assert "перезагруз" in plan.effect.lower()


def test_instant_fix_has_no_effect_notice():
    """У ящика эффект мгновенный, и лишняя оговорка путала бы оператора.

    Диалог с фразой «вступит в силу после перезагрузки» у правки, которая уже
    подействовала, заставит перезагружать кассу без причины.
    """
    from cashcontrol.internal.fixer import DrawerCloseFix

    assert DrawerCloseFix.effect_note == ""


def test_drawer_plan_effect_is_empty():
    fix = DrawerCloseFix()
    db = _DB({DrawerCloseFix.PROPERTY_KEY: "true"})
    plan = asyncio.run(fix.plan(db))
    assert plan is not None
    assert plan.effect == ""
