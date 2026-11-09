"""dns_info и loymax: причина неудачи видна, «нет данных» не путается с «нет чтения».

Пользователь с боевой кассы сообщил: «не удаётся лоймакс проверить, днс и т.д.».
Обе секции молчали одинаково — пустая белая секция без следа о причине.

* ``dns_info.py`` выполнял ``cat /etc/resolv.conf`` и результат проверял
  условием ``if result.success:``. Нет файла, нет прав, оборвался SSH — все
  три случая оставляли ``dns_servers = None`` и ``dns_error`` не
  записывался, то есть секция оставалась зелёной и пустой.
* ``loymax.py`` на любой отказ писал «Файл loymax.properties не найден».
  Оператор, у которого обрыв SSH или нет прав на файл, получал указание
  искать отсутствующий файл.

Правило, которое проверяется здесь: сбой чтения записывается в ``*_error`` с
настоящей причиной, а «прочитали, данных нет» остаётся данными без ошибки.
Различие видно по статусу секции: ERROR с текстом против COMPLETE с пустым
полем.
"""

from __future__ import annotations

from dataclasses import dataclass

import pytest

from cashcontrol.core.info.info_manager import (
    CollectionStatus,
    InfoCollector,
)
from cashcontrol.internal.collectors.dns_info import DNSInfoCollector
from cashcontrol.internal.collectors.loymax import (
    PROPS_PATH,
    LoymaxCollector,
)

RESOLV = (
    "search etk.local\nnameserver 172.18.0.202\nnameserver 77.88.8.8\n"
)

LOGIN_FILE = "loymax.login = shop_001\nloymax.enabled = true\n"


@dataclass
class _Result:
    stdout: str = ""
    stderr: str = ""
    exit_code: int = 0


class _SSH:
    def __init__(self, result: _Result | None = None, exc: Exception | None = None):
        self._result = result or _Result()
        self._exc = exc

    async def execute(self, command, timeout: float = 30.0):
        if self._exc is not None:
            raise self._exc
        return self._result


class _Session:
    def __init__(self, ssh: _SSH, *, connected: bool = True) -> None:
        self.host = "172.18.105.97"
        self.ssh_connected = connected
        self.ssh = ssh


async def _section_status(section: str, collector, data: dict) -> CollectionStatus:
    """Прогнать данные через InfoCollector и вернуть статус секции.

    Статус — то, что видит оператор: по нему «сбой чтения» отличается от
    «прочитали, данных нет». Путь взят из кода, а не нарисован: ошибка при
    чтении секции тоже должна быть видна.
    """

    class _Returns:
        async def collect(self, session):
            return dict(data)

    c = InfoCollector()
    return (await c._collect_one(None, section, _Returns())).status


# ── dns_info ────────────────────────────────────────────────────────────

async def test_dns_read_failure_reports_the_reason():
    info = await DNSInfoCollector().collect(
        _Session(_SSH(_Result("", "cat: /etc/resolv.conf: No such file", 1)))
    )

    assert info["dns_servers"] is None
    assert info["dns_error"], "причина не записана — оператор её не увидит"
    assert "/etc/resolv.conf" in info["dns_error"]
    assert "No such file" in info["dns_error"], (
        "причина подменена своей догадкой вместо текста cat"
    )


async def test_dns_failure_marks_section_as_error():
    """Пустая зелёная секция выглядит как «проверка прошла, данных нет»."""
    info = await DNSInfoCollector().collect(
        _Session(_SSH(_Result("", "cat: /etc/resolv.conf: Permission denied", 1)))
    )

    status = await _section_status("dns", DNSInfoCollector(), info)
    assert status is CollectionStatus.ERROR, (
        "сбой чтения помечен как успешная секция — причина потеряна в интерфейсе"
    )


async def test_dns_permission_denied_is_not_reported_as_missing_file():
    info = await DNSInfoCollector().collect(
        _Session(_SSH(_Result("", "cat: /etc/resolv.conf: Permission denied", 1)))
    )
    assert "Permission denied" in info["dns_error"]


async def test_dns_silent_failure_keeps_exit_code():
    """cat молчал — по одному пустому stderr причину не восстановить."""
    info = await DNSInfoCollector().collect(_Session(_SSH(_Result("", "", 2))))

    assert "2" in info["dns_error"], f"код возврата потерян: {info['dns_error']!r}"


async def test_dns_success_returns_servers():
    info = await DNSInfoCollector().collect(_Session(_SSH(_Result(RESOLV))))

    assert info["dns_servers"] == ["172.18.0.202", "77.88.8.8"]
    assert info["dns_error"] is None


async def test_dns_file_without_nameserver_is_data_not_failure():
    """Файл прочитан, имён серверов нет — это данные, а не сбой чтения."""
    info = await DNSInfoCollector().collect(
        _Session(_SSH(_Result("search etk.local\n")))
    )

    assert info["dns_servers"] is None
    assert info["dns_error"] is None, (
        "отсутствие nameserver выдано за сбой — «данных нет» и «чтение "
        "не удалось» снова слились"
    )
    assert await _section_status("dns", DNSInfoCollector(), info) is (
        CollectionStatus.COMPLETE
    )


async def test_dns_ssh_exception_reaches_the_error_field():
    info = await DNSInfoCollector().collect(
        _Session(_SSH(exc=RuntimeError("SSH разорван")))
    )

    assert "SSH разорван" in info["dns_error"]


async def test_dns_without_ssh_connection_reports_its_own_reason():
    info = await DNSInfoCollector().collect(
        _Session(_SSH(), connected=False)
    )

    assert info["dns_error"] == "SSH не подключён"


# ── loymax ──────────────────────────────────────────────────────────────

async def test_loymax_missing_file_says_so_with_the_path():
    info = await LoymaxCollector().collect(
        _Session(_SSH(_Result("", f"cat: '{PROPS_PATH}': No such file", 1)))
    )

    assert info["loymax_login"] is None
    assert "не найден" in info["loymax_error"]
    assert PROPS_PATH in info["loymax_error"]


async def test_loymax_permission_denied_is_not_reported_as_missing_file():
    """Прежний текст отправлял оператора искать несуществующий файл."""
    info = await LoymaxCollector().collect(
        _Session(_SSH(_Result("", f"cat: '{PROPS_PATH}': Permission denied", 1)))
    )

    assert "Permission denied" in info["loymax_error"]
    assert "не найден" not in info["loymax_error"]


async def test_loymax_ssh_exception_reaches_the_error_field():
    info = await LoymaxCollector().collect(
        _Session(_SSH(exc=RuntimeError("SSH разорван")))
    )

    assert "SSH разорван" in str(info["loymax_error"])


async def test_loymax_success_returns_login():
    info = await LoymaxCollector().collect(_Session(_SSH(_Result(LOGIN_FILE))))

    assert info["loymax_login"] == "shop_001"
    assert info["loymax_error"] is None


async def test_loymax_file_without_parameter_says_file_was_read():
    """Параметра нет, но файл прочитан: это разные причины."""
    info = await LoymaxCollector().collect(
        _Session(_SSH(_Result("loymax.enabled = true\n")))
    )

    assert info["loymax_login"] is None
    assert "loymax.login" in info["loymax_error"]
    assert "прочитан" in info["loymax_error"], (
        "оператор не поймёт, что файл на месте и параметра в нём нет"
    )


async def test_loymax_empty_parameter_is_reported_separately():
    info = await LoymaxCollector().collect(
        _Session(_SSH(_Result("loymax.login =\n")))
    )

    assert "пуст" in info["loymax_error"]


async def test_loymax_login_does_not_leak_from_next_line():
    """Живой файл тестового хоста: сначала комментарий, потом пустой login.

    Прежний шаблон использовал ``\\s``, а в него входит перевод строки, поэтому
    он перескакивал с ``loymax.login=`` на ``loymax.password=`` и отдавал
    значение из соседнего параметра. На тестовом хосте логином приходил
    текст комментария «#пароль кассы для данного логина».
    """
    real_file = (
        "#логин кассы в системе Loymax\n"
        "loymax.login=\n"
        "#пароль кассы для данного логина для доступа в Loymax\n"
        "loymax.password=\n"
    )

    info = await LoymaxCollector().collect(_Session(_SSH(_Result(real_file))))

    assert info["loymax_login"] is None, (
        f"в логин попал чужой параметр: {info['loymax_login']!r}"
    )
    assert "пароль" not in str(info["loymax_login"])
    assert "пуст" in info["loymax_error"]


async def test_loymax_login_is_read_from_its_own_line():
    real_file = (
        "#логин кассы в системе Loymax\n"
        "loymax.login = shop_001\n"
        "loymax.password = secret\n"
    )

    info = await LoymaxCollector().collect(_Session(_SSH(_Result(real_file))))

    assert info["loymax_login"] == "shop_001"
    assert info["loymax_error"] is None


async def test_loymax_without_ssh_connection_reports_its_own_reason():
    info = await LoymaxCollector().collect(_Session(_SSH(), connected=False))

    assert info["loymax_error"] == "SSH не подключён"


@pytest.mark.parametrize("name", ["dns", "loymax"])
async def test_failure_reaches_the_section_error_not_just_the_data(name):
    """Проблема должна быть видна в интерфейсе, а не остаться в словаре секции."""
    if name == "dns":
        info = await DNSInfoCollector().collect(
            _Session(_SSH(_Result("", "cat: /etc/resolv.conf: No such file", 1)))
        )
        section = "dns"
    else:
        info = await LoymaxCollector().collect(
            _Session(_SSH(_Result("", f"cat: '{PROPS_PATH}': No such file", 1)))
        )
        section = "loymax"

    class _Returns:
        async def collect(self, session):
            return dict(info)

    c = InfoCollector()
    collected = await c._collect_one(None, section, _Returns())

    assert collected.status is CollectionStatus.ERROR
    assert collected.error, (
        "текст ошибки не дошёл до секции — в интерфейсе причина не видна"
    )
    assert PROPS_PATH in collected.error or "/etc/resolv.conf" in collected.error
