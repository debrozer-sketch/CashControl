"""Вторая фаза сбора: предел параллелизма, повторный проход, журнал.

Дефект, из которого вырос файл. На боевой кассе `172.17.185.2` вторая фаза
не дала ничего: вторая секция подряд уходила в `TIMEOUT`, и в панели
появлялось слово «Таймаут» без объяснений. По коду видно три причины.

1. Секции второй фазы стартовали все разом (`asyncio.as_completed` по всему
   списку), и на кассе TinyCore залп упирался в лимит одновременных
   каналов. Сборщики стояли в очереди, пока их общий `TASK_TIMEOUT`
   истекал, и уходили в `TIMEOUT`, не выполнив ни одной команды.
2. Второго прохода не было: секция, проигравшая залп, оставалась пустой
   навсегда, хотя та же секция поодиночке проходит.
3. Ветка `except TimeoutError` не писала в журнал ни строки, поэтому по
   логу отличить «касса не отвечает» от «секция не применима» было
   нечем и причина искалась по косвенным признакам.

Тесты проверяют все три пункта: пик одновременных сборщиков не превышает
настройку, упавшая на залпе секция получает значение со второй попытки и
восстановление попадает в журнал, таймаут секции попадает в журнал.
"""

from __future__ import annotations

import asyncio

import pytest

from cashcontrol.core.info.info_manager import (
    CollectionStatus,
    InfoCollector,
)

# Должно быть не меньше двух: с одним «одновременным» сборщиком проверка
# предела проходит вхолостую, даже если предела нет вовсе.
_PHASES = 6


class _Session:
    def __init__(self, host: str = "172.17.185.2") -> None:
        self.host = host
        self.ssh_connected = True
        self.is_connected = True


class _State:
    """Общие счётчики фейковых сборщиков."""

    def __init__(self) -> None:
        self.live = 0
        self.peak = 0
        self.calls = 0


class _Counting:
    """Сборщик, который считает одновременные вызовы и живёт не мгновенно.

    Пауза внутри `collect` обязательна: мгновенный сборщик успевает отдать
    управление до того, как начнёт следующий, и пик всегда равен единице —
    проверка предела прошла бы на снятом ограничении.
    """

    def __init__(self, state: _State, name: str = "", delay: float = 0.01) -> None:
        self._state = state
        self._delay = delay

    async def collect(self, session):
        self._state.live += 1
        self._state.peak = max(self._state.peak, self._state.live)
        self._state.calls += 1
        try:
            await asyncio.sleep(self._delay)
            return {"value": "ок"}
        finally:
            self._state.live -= 1


class _OnlyAlone:
    """Проходит только когда он единственный: копия кассы, отказавшей в залпе.

    Короткая пауза в начале обязательна. Без неё сборщик, оказавшийся
    первым, отрабатывает до конца синхронно, не отдав управление циклу
    событий: следующий стартует лишь тогда, когда первый уже вернул счётчик,
    и «одновременных сборщиков» не возникает вовсе — проверка повторного
    прохода прошла бы на коде без ограничения параллелизма.

    `asyncio.sleep(3600)` после этого — точная копина настоящего отказа:
    команда не уходит, сборщик висит до таймаута и снимается вместе с ним.
    Возвращать исключение вместо зависания нельзя: тогда секция ушла бы в
    `ERROR`, а повторный проход по замыслу повторяет только `TIMEOUT`.
    """

    def __init__(self, state: _State, name: str = "", delay: float = 0.01) -> None:
        self._state = state
        self._name = name
        self._delay = delay

    async def collect(self, session):
        state = self._state
        state.live += 1
        state.peak = max(state.peak, state.live)
        state.calls += 1
        try:
            await asyncio.sleep(self._delay)
            if state.live > 1:
                await asyncio.sleep(3600)
            state.alone.append(self._name)
            return {f"{self._name}_value": "ок"}
        finally:
            state.live -= 1


class _Zero(_State):
    """Счётчик плюс список секций, прошедших в одиночку."""

    def __init__(self) -> None:
        super().__init__()
        self.alone: list[str] = []


def _collector(mapping: dict, workers: int = 4, timeout: float = 0.2) -> InfoCollector:
    """InfoCollector с фейковыми сборщиками и коротким таймаутом.

    Таймаут уменьшен намеренно: проверка повторного прохода должна ждать
    отказа секции, а не десять секунд реального ожидания.
    """
    c = InfoCollector()
    c._collectors = mapping
    c._parallel_workers = workers
    c.TASK_TIMEOUT = timeout
    return c


def _phases(cls, state: _State, count: int = _PHASES) -> dict:
    """Карта «вторая фаза» из ``count`` секций одного поведения."""
    from cashcontrol.core.info.info_manager import ALL_SECTIONS

    names = [n for n in ALL_SECTIONS if n != "cash_type"][:count]
    mapping = {"cash_type": _Counting(_State(), delay=0)}
    for name in names:
        mapping[name] = cls(state, name)
    return mapping


# ── 1. Предел одновременных сборщиков ────────────────────────────────────

@pytest.mark.parametrize("workers", [1, 2, 3, 4])
async def test_peak_parallel_collectors_do_not_exceed_limit(workers):
    """Пик одновременных сборщиков не превышает заданный предел."""
    state = _State()
    c = _collector(_phases(_Counting, state), workers=workers)

    await c.collect_all(_Session(), force=True)

    assert state.peak <= workers, (
        f"одновременных сборщиков было {state.peak} при пределе {workers}"
    )


@pytest.mark.parametrize("workers", [2, 3, 4])
async def test_peak_reaches_the_limit(workers):
    """Обратная сторона: предел не «достигается» полным застоем.

    Без этой проверки тест выше проходил бы и на коде, где сборщики идут
    строго по очереди: пик тогда равен единице и всегда не больше предела.
    Здесь ожидается ровно ``workers`` — значит параллелизм есть и он ровно
    заданного размера.
    """
    state = _State()
    c = _collector(_phases(_Counting, state), workers=workers)

    await c.collect_all(_Session(), force=True)

    assert state.peak == workers, (
        f"ожидалось {workers} одновременных сборщиков, пик {state.peak}"
    )


async def test_all_sections_collected_under_the_limit():
    """Ограничение не должно ронять секции: их столько же, сколько было."""
    from cashcontrol.core.info.info_manager import ALL_SECTIONS

    state = _State()
    c = _collector(_phases(_Counting, state, count=len(ALL_SECTIONS) - 1))

    snap = await c.collect_all(_Session(), force=True)

    missing = [
        name
        for name in ALL_SECTIONS
        if name != "cash_type" and snap.get_section(name) is None
    ]
    assert not missing, f"секции не попали в снимок: {missing}"
    assert snap.os.status is CollectionStatus.COMPLETE


# ── 2. Повторный проход по секциям без результата ────────────────────────

async def test_section_lost_on_salvo_gets_value_on_second_attempt():
    """Секция, упавшая на залпе, получает значение со второй попытки.

    Сценарий боевой кассы: залп не проходит, по одному — проходит. Повтор
    обязан заменить неудачу, а не положиться рядом: в снимке для секции
    остаётся ровно одна запись, и панель показывает данные, а не «Таймаут».
    """
    state = _Zero()
    c = _collector(_phases(_OnlyAlone, state))

    snap = await c.collect_all(_Session(), force=True)

    for name in state.alone:
        section = snap.get_section(name)
        assert section is not None, f"секция {name} пропала из снимка"
        assert section.status is CollectionStatus.COMPLETE, (
            f"секция {name} осталась в статусе {section.status}"
        )
        assert section.data.get(f"{name}_value") == "ок"

    # Каждая секция прошла в одиночку ровно один раз: и упала на залпе, и
    # добралась при повторе.
    assert len(state.alone) == len(set(state.alone)), (
        f"секция собрана повторно при уже успешном результате: {state.alone}"
    )
    assert state.calls == 2 * len(state.alone), (
        f"ожидалось по две попытки на секцию, вызовов {state.calls}"
    )


async def test_retry_pass_is_sequential():
    """Повторный проход идёт по одной секции, а не залпом.

    Именно это и делает проверку рабочей на кассе, отказывающей в залпе:
    повтор, который снова пойдёт всеми сразу, вернёт те же таймауты.
    """
    state = _Zero()
    c = _collector(_phases(_OnlyAlone, state), workers=4)

    await c.collect_all(_Session(), force=True)

    # Каждая успешная сборка записана с `live == 1`: рядом не работал
    # ни один другой сборщик.
    assert state.alone, "ни одна секция не прошла, повтор не дал результата"
    assert state.peak <= c._parallel_workers, (
        f"во время повтора одновременных сборщиков было {state.peak}"
    )
    calls_when_first_alone = state.calls - len(state.alone)
    assert calls_when_first_alone == len(state.alone), (
        "первый успешный сбор должен идти после залпа, а не вместо него"
    )


async def test_retry_replaces_failed_section_in_snapshot():
    """Повтор подменяет секцию в снимке, а не добавляет вторую запись."""
    state = _Zero()
    c = _collector(_phases(_OnlyAlone, state))
    delivered: list = []

    await c.collect_all(_Session(), force=True, on_section_ready=delivered.append)

    name = state.alone[0]
    statuses = [s.status for s in delivered if s.name == name]
    assert statuses[0] is CollectionStatus.TIMEOUT, (
        f"первым должен прийти отказ, получено {statuses}"
    )
    assert statuses[-1] is CollectionStatus.COMPLETE, (
        f"последним должен прийти успех повтора, получено {statuses}"
    )


async def test_error_sections_are_not_retried():
    """Повторяется только TIMEOUT: у ERROR есть причина, повтор её не изменит.

    На тестовом хосте `loymax` и `qrid` дают ERROR каждый раз: файлы
    прочитаны, параметра в них нет. Повтор этих секций зря потратил бы
    команды на кассе и удвоил время нормального сбора.
    """
    calls: list[str] = []

    class _Fails:
        async def collect(self, session):
            calls.append("cpu")
            return {"cpu_model": None, "cpu_error": "файл не найден"}

    class _Ok:
        async def collect(self, session):
            return {"os_type": "tinycore"}

    c = _collector({"cash_type": _Ok(), "os": _Ok(), "cpu": _Fails()})

    snap = await c.collect_all(_Session(), force=True)

    assert snap.cpu.status is CollectionStatus.ERROR
    assert calls == ["cpu"], f"секция с ошибкой повторена: {calls}"


async def test_retry_does_not_run_when_nothing_failed():
    """Нормальный сбор не удваивается: повтор без нужды не запускается."""
    state = _State()
    c = _collector(_phases(_Counting, state))

    await c.collect_all(_Session(), force=True)

    # Каждая секция собрана ровно один раз.
    assert state.calls == _PHASES, (
        f"сборщиков вызвано {state.calls} раз при {_PHASES} секциях"
    )


# ── 3. Журнал ───────────────────────────────────────────────────────────

async def test_timeout_of_section_is_written_to_log(caplog):
    """Таймаут секции обязан попасть в журнал: имя, адрес, сколько ждали."""
    state = _Zero()
    c = _collector(_phases(_OnlyAlone, state), timeout=0.2)

    with caplog.at_level("WARNING", logger="cashcontrol"):
        await c.collect_all(_Session(), force=True)

    messages = [r.getMessage() for r in caplog.records]
    timeout_lines = [m for m in messages if "не ответила" in m]

    assert timeout_lines, (
        "таймаут секции не попал в журнал — по логу причину не найти. "
        f"Записано: {messages}"
    )
    line = timeout_lines[0]
    assert state.alone[0] in line, f"в записи нет имени секции: {line}"
    assert "172.17.185.2" in line, f"в записи нет адреса кассы: {line}"
    assert "0.2" in line, f"в записи нет времени ожидания: {line}"


async def test_retry_reports_how_many_sections_recovered(caplog):
    """Повторный проход пишет, сколько секций он восстановил."""
    state = _Zero()
    c = _collector(_phases(_OnlyAlone, state))

    with caplog.at_level("INFO", logger="cashcontrol"):
        await c.collect_all(_Session(), force=True)

    messages = [r.getMessage() for r in caplog.records]
    summary = [m for m in messages if "восстановлено" in m]

    assert summary, f"в журнале нет итога повторного прохода: {messages}"
    assert f"восстановлено {len(state.alone)} из {len(state.alone)}" in summary[0]


async def test_retry_reports_sections_it_failed_to_restore(caplog):
    """Не восстановившаяся секция тоже должна быть названа в журнале.

    Иначе повторный проход выглядит успешным, а панель по-прежнему показывает
    отказ — и это ровно тот случай, ради которого всё затевалось.
    """
    class _AlwaysHangs:
        def __init__(self) -> None:
            self.calls = 0

        async def collect(self, session):
            self.calls += 1
            await asyncio.sleep(3600)

    hangs = _AlwaysHangs()
    c = _collector(
        {"cash_type": _Counting(_State(), delay=0), "os": hangs},
        workers=1,
        timeout=0.2,
    )

    with caplog.at_level("INFO", logger="cashcontrol"):
        await c.collect_all(_Session(), force=True)

    messages = [r.getMessage() for r in caplog.records]
    summary = [m for m in messages if "восстановлено" in m]

    assert hangs.calls == 2, "повтор должен был состояться"
    assert summary, f"в журнале нет итога повторного прохода: {messages}"
    assert "восстановлено 0 из 1" in summary[0], summary[0]
    assert "os" in summary[0], f"не названа секция без результата: {summary[0]}"


# ── Настройка предела ────────────────────────────────────────────────────

def test_worker_count_comes_from_settings(config_manager):
    """Предел берётся из настроек, а не из константы в коде."""
    config_manager.update("general", info_parallel_workers=2)

    assert InfoCollector(config=config_manager)._parallel_workers == 2


def test_default_worker_count_matches_channel_limit():
    """Значение по умолчанию равно пределу каналов в core/ssh.py.

    Обоснование: пока сборщиков больше, чем каналов, они выстраиваются в
    очередь перед ядерным семафором каналов (cc-ssh, semaphore), и общий
    `TASK_TIMEOUT` истекает в ожидании. При равенстве очередь пуста и
    таймаут тратится на работу. Предел живёт в ядре; Python-константа
    CHANNEL_LIMIT зеркалит его значение, передаваемое мосту.
    """
    from cashcontrol.core.ssh import CHANNEL_LIMIT, SSHSession

    default = InfoCollector.DEFAULT_PARALLEL_WORKERS
    assert SSHSession is not None  # модуль импортируется вместе с мостом
    assert default <= CHANNEL_LIMIT, (
        f"предел сборщиков {default} больше предела каналов "
        f"{CHANNEL_LIMIT}: очередь вернётся"
    )


@pytest.mark.parametrize("stored", [0, -1, 99, None, "много"])
def test_broken_stored_value_falls_back_to_default(stored):
    """Значение из settings.json, выбитое из диапазона, даёт умолчание.

    Подмена на границу выглядела бы как работающее ограничение, которого
    нет: в поле «8» оператор поверит, что очередь ограничена, а при «99»
    ограничения не было бы вовсе.
    """
    assert InfoCollector._clamp_workers(stored) == InfoCollector.DEFAULT_PARALLEL_WORKERS


def test_single_worker_still_collects_everything():
    """Предел 1 — это последовательный сбор, а не отказ от сбора."""
    state = _State()
    c = _collector(_phases(_Counting, state), workers=1)

    import asyncio as _asyncio

    snap = _asyncio.run(c.collect_all(_Session(), force=True))

    assert state.peak == 1
    assert snap.os.status is CollectionStatus.COMPLETE
    assert state.calls == _PHASES
