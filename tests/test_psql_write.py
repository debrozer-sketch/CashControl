"""Пишущая половинка psql: значение не должно вырваться из строки в оболочке.

Читающая команда в ``_psql.py`` проверяется в ``test_psql_collectors.py``, и там
запрет держится на коде: ``assert_read_only`` не даёт собрать команду с ``-f``,
``\\i`` и записью. Пишущая команда — обратный случай, запрет на неё не
применим, и вместо него остаётся ровно одно средство защиты: значение
допускается только из безопасного набора символов.

Средство это единственное, потому что SQL собирается строкой и уходит внутрь
двойных кавычек оболочки:

    "$PSQL" -U postgres -d catalog -t -A -c "UPDATE ... SET property_value = '<значение>' ..."

Что стоит за каждым отклонённым символом: двойная кавычка закрывает аргумент
``-c`` и всё после неё оболочка читает как команды; ``$`` и backtick раскрывают
подстановку; ``\\`` уходит в пару к следующему символу и тоже способен
перекрыть границу; точка с запятой завершает оператор SQL, а всё, что после неё,
psql выполнит отдельным запросом — то есть записью, которой никто не заказывал;
пробел разрывает один аргумент на два.

Значение приходит с кассы (откат возвращает прочитанное ранее), поэтому
проверка стоит не «в доверии к вызывающему коду», а перед сборкой команды: иначе
достаточно одного нового вызова с данными кассы, чтобы получить выполнение
произвольной команды на боевой кассе от имени пользователя postgres.

Тесты не запускают оболочку и не ходят по сети: проверяется собранная строка и
её устройство, потому что уехавшая на кассу команда отличается от проверяемой
только хостом, а не экранированием.
"""

from __future__ import annotations

from dataclasses import dataclass

import pytest

from cashcontrol.core.info.collectors._psql import (
    PSQL_NOT_FOUND_MARKER,
    build_read_command,
    build_write_command,
    read_only_violation,
    read_value,
)

KEY = "retailOnlyDrawerClose"

# Символы, которых в тексте SQL быть не может по построению: ни кавычка, ни
# подстановка, ни слэш в него не попадают. Пробел и точка с запятой входят в
# саму конструкцию ``SET ... = 'x' WHERE ...;`` и потому как «вредные» не
# годятся — они разбираются сравнением с ожидаемым SQL.
SHELL_BREAKERS = ('"', "`", "$", "\\")


@dataclass
class _Result:
    """Двойник ``ExecResult``: разбор читает только эти три поля."""

    stdout: str = ""
    stderr: str = ""
    exit_code: int = 0


def _ok(value: str) -> _Result:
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
    """Касса без сети: ответ на команду задан заранее, по её содержимому."""

    def __init__(self, result: _Result | None = None) -> None:
        self.host = "172.17.185.1"
        self._result = result or _Result(stdout="true\n")
        self.commands: list[str] = []
        self.writes: list[str] = []

    async def exec(self, command: str, timeout: float = 30.0) -> _Result:
        self.commands.append(command)
        if _is_write(command):
            self.writes.append(command)
        return self._result

    async def run(self, command: str, timeout: float = 30.0):
        result = await self.exec(command)
        return result.exit_code, result.stdout, result.stderr


def _sql_fragment(command: str) -> str:
    """Текст, уходящий в psql через ``-c``: именно он в двойных кавычках."""
    return command.rsplit('-c "', 1)[1].removesuffix('"')


# ── команда: точечная, идемпотентная, без выполнения файлов ──────────────

def test_write_command_touches_exactly_one_property():
    """Запись точечная: чужие свойства и строки трогать нельзя."""
    command = build_write_command(KEY, "false")

    assert "UPDATE sales_management_properties" in command
    assert "SET property_value = 'false'" in command
    assert f"WHERE property_key = '{KEY}'" in command
    assert "WHERE property_key IS NOT NULL" not in command, (
        "условие ослаблено — под запись попадут чужие строки"
    )
    assert command.count("UPDATE") == 1, "в команде больше одной операции записи"


def test_write_command_is_idempotent_by_comparing_the_old_value():
    """Повтор должен быть no-op и на уровне SQL, а не только в коде исправления.

    Кнопку «Исправить» можно нажать дважды, а план строится до записи, то есть
    между планом и записью значение могли уже поменять. Условие
    ``IS DISTINCT FROM`` делает повторную запись пустой операцией даже если она
    всё-таки отправится.

    Именно ``IS DISTINCT FROM``, а не ``<>``: у незаписанных ключей вроде
    DNS1/DNS2 значение ``NULL``, а ``NULL <> 'x'`` — не истина и не ложь, а
    неизвестность, поэтому обычное сравнение пропускает такую строку. Запись
    уходила на кассу, задевала ноль строк и возвращала код 0: и касса, и
    оператор видели успех при неизменном значении. Найдено на 172.18.105.97.
    """
    sql = _sql_fragment(build_write_command(KEY, "false"))

    assert "AND property_value IS DISTINCT FROM 'false'" in sql, (
        "повторная запись не идемпотентна — лишний UPDATE уходит на кассу"
    )
    # Условие обязано быть в WHERE, а не висеть в SET: иначе оно сравнивает
    # новое значение с новым и всегда истинно.
    where = sql.split("WHERE", 1)[1]
    assert "IS DISTINCT FROM 'false'" in where
    assert "<>" not in sql, (
        "обычное сравнение не задевает строку со значением NULL, а такие "
        "ключи на кассе есть"
    )


def test_write_command_matches_a_row_whose_value_is_null():
    """Ключ со значением NULL обязан задеваться записью.

    На 172.18.105.97 у DNS1 и DNS2 значение NULL, а не пустая строка. При
    обычном сравнении условие ``property_value <> 'x'`` даёт неизвестность,
    UPDATE задевает ноль строк и возвращает код 0 — то есть отчёт об успехе
    при неизменном значении. Именно это и случилось.
    """
    sql = _sql_fragment(build_write_command("DNS1", "77.88.8.8"))

    assert "IS DISTINCT FROM '77.88.8.8'" in sql
    # IS DISTINCT FROM — единственное сравнение, вердикт которого для NULL
    # осмыслен: NULL отличается от непустой строки.
    assert "<>" not in sql


def test_write_command_never_executes_a_file():
    """Запись не вправе брать файл с кассы, даже если она пишущая.

    Ровно этим соблазн и опасен: ``/home/tc/storage/drawer.sql`` на кассе уже
    лежит, и команда с ``-f`` выполнила бы файл целиком.
    """
    command = build_write_command(KEY, "false")

    for forbidden in ("-f ", "--file", r"\i", r"\ir", r"\include"):
        assert forbidden not in command, f"{forbidden!r} в пишущей команде"


def test_write_command_keeps_the_sql_in_one_double_quoted_argument():
    """Весь SQL обязан быть одним аргументом ``-c`` в двойных кавычках.

    Без кавычек оболочка разобьёт аргумент по пробелам, а точка с запятой в
    конце станет концом команды: ``UPDATE ... ; rm -rf /`` выполнилось бы
    вместе с поиском psql. Проверяется на собранной строке, а не на
    рассуждении о коде сборки.
    """
    command = build_write_command(KEY, "false")

    assert '-c "UPDATE ' in command, "аргумент -c не открыт двойной кавычкой"
    assert command.endswith(';"'), "аргумент -c не закрыт двойной кавычкой"
    assert command.count("-c ") == 1, "у psql больше одного аргумента -c"


def test_write_command_uses_the_found_psql_not_a_hardcoded_path():
    """Причина прошлой поломки drawer_close — зашитый путь к клиенту."""
    command = build_write_command(KEY, "false")

    assert "command -v psql" in command, "клиент не ищется"
    assert '"$PSQL" -U postgres -d catalog' in command, "исполняется не найденный psql"
    assert PSQL_NOT_FOUND_MARKER in command, (
        "нет метки «psql не найден» — отказ инструмента не отличить от отказа БД"
    )
    assert "exit 127" in command, "ненулевой код возврата при отсутствии psql не задан"


def test_write_command_goes_through_the_socket_without_a_tcp_attempt():
    """Осознанное отличие от чтения, зафиксировано тестом.

    Чтение делает вторую попытку через ``-h 127.0.0.1``, запись — нет. Повтор
    тут безопасен (условие ``<>``), но и без него оператор на кассе без
    TCP-слушателя получит отказ записи вместо исправления. Закреплено явно:
    если вторая попытка появится, тест покажет это как изменение поведения.
    """
    assert "-h 127.0.0.1" not in build_write_command(KEY, "false")


# ── значение: выход из строки в оболочке ─────────────────────────────────

@pytest.mark.parametrize(
    "value",
    [
        'false" ; rm -rf /',      # закрывает -c и добавляет команду
        'false"; rm -rf / #',     # то же с закрывающим комментарием
        "false$(id)",             # подстановка команды
        "false`id`",              # backtick-подстановка
        "false\\",                # висящий обратный слэш
        'false\\" ; rm -rf /',    # слэш экранирует кавычку и граница смещается
        "false; rm -rf /",       # вторая SQL-операция
        "false true",             # пробел разрывает аргумент
        "false\ttrue",
        "'false'",                # кавычка SQL
        "false\ntrue",            # перевод строки
        "false&&id",
        "false|id",
        "false>out",
        "false&",
        '"',
        "$",
        "",
        "a" * 201,                # длиннее разрешённых 200 символов
    ],
)
def test_write_command_refuses_a_value_that_breaks_out_of_the_quotes(value):
    """Главная проверка файла: экранирующих символов быть не может вовсе.

    Ожидаемый порядок важен: значение проверяется до сборки SQL, поэтому
    отказ не может оставить в команде половину текста.
    """
    with pytest.raises(ValueError, match="значение"):
        build_write_command(KEY, value)


@pytest.mark.parametrize(
    "value",
    ["true", "false", "TRUE", "False", "0", "1", "1.5", "-1", "a_b", "a-b",
     "a:b", "a.b", "A" * 200],
)
def test_write_command_accepts_only_the_safe_alphabet(value):
    """Разрешённое значение обязано пережить двойные кавычки оболочки.

    Проверка не по регулярке, а по собранной команде: регулярку можно расширить
    позже, и тогда защита должна сработать здесь, а не на боевой кассе. SQL
    сверяется целиком с ожидаемым, поэтому «лишний кусок после значения» тоже
    поймается.
    """
    command = build_write_command(KEY, value)
    fragment = _sql_fragment(command)

    for breaker in SHELL_BREAKERS:
        assert breaker not in fragment, (
            f"{breaker!r} попал в аргумент -c: значение {value!r} вырвется наружу"
        )
    assert fragment == (
        "UPDATE sales_management_properties "
        f"SET property_value = '{value}' "
        f"WHERE property_key = '{KEY}' "
        f"AND property_value IS DISTINCT FROM '{value}';"
    ), "в SQL появилось что-то кроме одной точечной записи"
    assert fragment.count("'") == 6, (
        # три литерала: новое значение, ключ, старое значение для сравнения
        f"кавычек {fragment.count(chr(39))}, а должно быть ровно шесть — "
        "значение не осталось единственным литералом"
    )


def test_write_command_refuses_a_key_that_is_not_a_table_identifier():
    """Ключ тоже попадает внутрь SQL, и защищать его надо наравне со значением."""
    for key in (
        f"{KEY}'; drop table sales_management_properties; --",
        f"{KEY} OR 1=1",
        "ключ",
        "key with space",
        "",
    ):
        with pytest.raises(ValueError, match="ключ"):
            build_write_command(key, "false")


def test_write_command_error_shows_what_was_rejected():
    """Текст отказа должен содержать сам ввод: иначе его не найти в журнале."""
    with pytest.raises(ValueError) as excinfo:
        build_write_command(KEY, 'false" ; rm -rf /')

    message = str(excinfo.value)
    assert "rm -rf" in message, "в отказе нет отвергнутого значения"
    assert "._:-" in message, "не сказано, что именно разрешено"

    with pytest.raises(ValueError) as excinfo:
        build_write_command("bad key", "false")

    assert "bad key" in str(excinfo.value), "в отказе нет отвергнутого ключа"


def test_key_and_value_are_both_checked_before_anything_is_built():
    """Ни один отказ не должен оставить в руках вызывающего половину команды.

    Порядок проверок зафиксирован явно: ключ разбирается раньше значения.
    Значение с кавычкой и недопустимым ключом должно отказать по ключу, иначе
    в тексте отказа будет «исправляемое» значение вместо настоящей причины.
    """
    with pytest.raises(ValueError, match="значение"):
        build_write_command(KEY, 'false" ; rm -rf /')

    with pytest.raises(ValueError, match="ключ"):
        build_write_command("плохой ключ", 'false" ; rm -rf /')


# ── read_value: чтение, а не запись ──────────────────────────────────────

async def test_read_value_returns_the_property_as_is():
    session = _Session(_ok("true"))

    assert await read_value(session, KEY) == "true"


@pytest.mark.parametrize(
    "result",
    [_no_rows(), _no_psql(), _failed()],
    ids=["no_rows", "no_psql", "connect_failed"],
)
async def test_read_value_is_none_when_it_could_not_be_read(result):
    """Отказ чтения и «свойства нет» — оба дают None, и это не «true»."""
    assert await read_value(_Session(result), KEY) is None


async def test_read_value_uses_the_shared_read_command():
    """Своя копия команды чтения — это и был исходный рассинхрон psql."""
    session = _Session(_ok("false"))

    await read_value(session, KEY)

    assert session.commands == [build_read_command(KEY)]
    assert session.writes == [], "чтение не должно ничего записывать"


async def test_read_value_sends_nothing_for_an_unsafe_key():
    """Проверка ключа обязана случиться до отправки команды на кассу."""
    session = _Session(_ok("true"))

    with pytest.raises(ValueError, match="ключ"):
        await read_value(session, f"{KEY}'; drop table x; --")

    assert session.commands == [], "на кассу ушла команда с непроверенным ключом"


async def test_read_command_passes_the_read_only_guard():
    """Читающая команда записи не содержит, иначе проверка перестаёт быть чтением."""
    session = _Session(_ok("true"))

    await read_value(session, KEY)

    for command in session.commands:
        assert read_only_violation(command) is None, f"команда не только читает: {command!r}"


# ── Пакетная запись ────────────────────────────────────────────────────
#
# `DNSFix` пишет через `build_write_batch_command`, а не через точечную
# запись. Идемпотентность и отказ на пустом словаре были проверены только для
# точечной: мутация «вернуть `<>` в пакетную» оставляла весь набор зелёным,
# то есть исправление могло бы дважды записать значение на кассе.


def test_batch_write_command_is_idempotent_per_key():
    """Каждый UPDATE обязан сравнивать через IS DISTINCT FROM.

    Обычное `<>` не задевает строку со значением NULL, а у DNS1/DNS2 на кассе
    значение как раз NULL. Такая запись ушла бы, вернула код 0 и ничего бы не
    изменила — мы видели это на 172.18.105.97.
    """
    from cashcontrol.core.info.collectors._psql import build_write_batch_command

    sql = _sql_fragment(build_write_batch_command({"DNS1": "77.88.8.8", "DNS2": "192.168.0.254"}))

    assert sql.count("IS DISTINCT FROM") == 2, (
        "условие идемпотентности должно стоять у каждого UPDATE: с обычным "
        "сравнением запись не заденет строку со значением NULL"
    )
    assert "<>" not in sql


def test_batch_write_command_is_one_transaction():
    """Обе строки одной транзакцией: раздельные команды оставили бы кассу
    с половиной записанного, и ни одна из них об этом не сообщала бы."""
    from cashcontrol.core.info.collectors._psql import build_write_batch_command

    sql = _sql_fragment(build_write_batch_command({"DNS1": "1.1.1.1", "DNS2": "2.2.2.2"}))

    assert sql.startswith("BEGIN;")
    assert sql.endswith("COMMIT;")
    assert sql.count("COMMIT;") == 1
    assert sql.count("UPDATE") == 2


def test_batch_write_refuses_an_empty_mapping():
    """Пустой словарь дал бы команду без единого UPDATE — тихий успех."""
    from cashcontrol.core.info.collectors._psql import build_write_batch_command

    with pytest.raises(ValueError):
        build_write_batch_command({})


@pytest.mark.parametrize(
    "values",
    [
        {"": "1.1.1.1"},
        {"плохой ключ": "1.1.1.1"},
        {"DNS1": ""},
        {"DNS1": "1.1.1.1; DROP TABLE sales_management_properties"},
        {"DNS1": "1.1.1.1$(id)"},
        {"DNS1": "1.1.1.1`id`"},
        {"DNS1": "1.1.1.1\\id"},
        {"DNS1": "x" * 201},
    ],
)
def test_batch_write_validates_key_and_value(values):
    """Экранирование пакетной записи — то же, что и у точечной."""
    from cashcontrol.core.info.collectors._psql import build_write_batch_command

    with pytest.raises(ValueError):
        build_write_batch_command(values)


def test_batch_write_keeps_the_sql_in_one_quoted_argument():
    """Весь SQL — один аргумент -c: разрыв кавычек выполнил бы хвост."""
    from cashcontrol.core.info.collectors._psql import build_write_batch_command

    sql = _sql_fragment(build_write_batch_command({"DNS1": "1.1.1.1"}))
    assert sql.count("'") % 2 == 0, "нечётное число кавычек: SQL разорван"
