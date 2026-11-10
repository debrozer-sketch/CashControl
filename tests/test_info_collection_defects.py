"""Сбор информации: кэш, статус секции и загрузка TOML-коллекторов.

Три дефекта из бэклога:

1. Снимок клался в кэш безусловно, даже когда все секции в состоянии
   ERROR. Обрыв SSH отравлял кэш на info_cache_ttl, повторные попытки
   возвращали тот же битый снимок, а кнопка «Переподключить» не
   появлялась, потому что collect_all возвращался раньше.
2. Статус секции считался COMPLETE по умолчанию, в том числе для
   коллекторов, записавших ``*_error``. В интерфейсе это зелёная секция
   с текстом ошибки.
3. Сбойный TOML-коллектор проглатывался двумя ``except Exception: pass``,
   поэтому пользователь правил файл, коллектор не появлялся, а причину
   найти было негде.
"""

from __future__ import annotations

import asyncio

import pytest

from cashcontrol.core.info.info_manager import (
    CollectionStatus,
    InfoCollector,
)


class _Session:
    def __init__(self, host: str = "10.0.0.1") -> None:
        self.host = host
        self.ssh_connected = True
        self.is_connected = True


class _Ok:
    async def collect(self, session):
        return {"value": "ok"}


class _Broken:
    async def collect(self, session):
        return {"cpu_model": None, "cpu_error": "Файл не найден: /proc/cpuinfo"}


class _Raises:
    async def collect(self, session):
        raise RuntimeError("SSH недоступен")


def _collector(mapping: dict) -> InfoCollector:
    c = InfoCollector()
    c._collectors = mapping
    return c


# ── 1. Кэш при полном провале ──────────────────────────────────────────

async def test_total_failure_is_not_cached():
    """Главный сценарий: обрыв SSH не должен отравлять кэш.

    cash_type собирается тоже по SSH, поэтому при обрыве падает и он.
    """
    c = _collector({"cash_type": _Raises(), "os": _Raises(), "cpu": _Raises()})
    session = _Session()

    await c.collect_all(session, force=True)

    assert session.host not in c._cache, "битый снимок попал в кэш"


async def test_broken_cache_is_dropped_on_next_failure():
    """Если в кэше лежал рабочий снимок, новый провал его сбрасывает."""
    c = _collector({"cash_type": _Ok(), "os": _Ok()})
    session = _Session()
    await c.collect_all(session, force=True)
    assert session.host in c._cache

    # Следующий сбор полностью провалился: старый снимок больше не годится
    c._collectors = {"cash_type": _Raises(), "os": _Raises()}
    await c.collect_all(session, force=True)

    assert session.host not in c._cache, "старый битый снимок остался в кэше"


async def test_partial_success_is_cached():
    """Частичный успех кэшируется: данные есть, отказ одного коллектора не
    должен лишать пользователя остальных секций."""
    c = _collector({"cash_type": _Ok(), "os": _Ok(), "cpu": _Raises()})
    session = _Session()

    await c.collect_all(session, force=True)

    assert session.host in c._cache


async def test_failed_snapshot_is_returned_to_caller():
    """Даже без кэша снимок возвращается, GUI должен показать ошибку."""
    c = _collector({"cash_type": _Raises(), "os": _Raises()})
    session = _Session()

    snap = await c.collect_all(session, force=True)

    assert snap.os.status is CollectionStatus.ERROR


async def test_cache_hit_within_ttl_returns_snapshot():
    c = _collector({"cash_type": _Ok(), "os": _Ok()})
    session = _Session()

    first = await c.collect_all(session, force=True)
    second = await c.collect_all(session)

    assert second is first


# ── 2. Статус секции по ошибке коллектора ──────────────────────────────

async def test_error_field_marks_section_as_error():
    c = _collector({"cash_type": _Ok(), "cpu": _Broken()})
    session = _Session()

    snap = await c.collect_all(session, force=True)

    assert snap.cpu.status is CollectionStatus.ERROR, (
        "секция с записанной ошибкой отмечена как complete"
    )
    assert snap.cpu.error and "cpuinfo" in snap.cpu.error


async def test_skipped_wins_over_error():
    """SKIPPED приоритетнее ERROR: коллектор решил, что данных не нужно."""
    class _Skip:
        async def collect(self, session):
            return {"x": None, "x_skipped": "1", "x_error": "нет БД"}

    c = _collector({"cash_type": _Ok(), "cpu": _Skip()})
    snap = await c.collect_all(_Session(), force=True)

    assert snap.cpu.status is CollectionStatus.SKIPPED


async def test_skipped_accepts_integer_flag():
    class _SkipInt:
        async def collect(self, session):
            return {"x": None, "x_skipped": 1}

    c = _collector({"cash_type": _Ok(), "cpu": _SkipInt()})
    snap = await c.collect_all(_Session(), force=True)

    assert snap.cpu.status is CollectionStatus.SKIPPED


async def test_healthy_section_stays_complete():
    c = _collector({"cash_type": _Ok(), "os": _Ok()})
    snap = await c.collect_all(_Session(), force=True)

    assert snap.os.status is CollectionStatus.COMPLETE
    assert snap.os.error is None


async def test_error_field_absent_means_complete():
    class _ErrNone:
        async def collect(self, session):
            return {"v": "x", "v_error": None}

    c = _collector({"cash_type": _Ok(), "cpu": _ErrNone()})
    snap = await c.collect_all(_Session(), force=True)

    assert snap.cpu.status is CollectionStatus.COMPLETE


def test_collect_one_raises_marks_error():
    """Исключение из коллектора по-прежнему даёт ERROR, а не COMPLETE."""
    c = InfoCollector()
    section = asyncio.run(c._collect_one(None, "cpu", _Raises()))

    assert section.status is CollectionStatus.ERROR
    assert "SSH недоступен" in section.error


# ── 3. Сбойный TOML-коллектор виден ────────────────────────────────────

def test_broken_toml_collector_is_logged(tmp_path, caplog):
    from cashcontrol.infrastructure import path_resolver

    (tmp_path / "good.toml").write_text(
        '[collector]\nname = "тест"\nlabel = "Тест"\n\n'
        '[[fields]]\nkey = "k"\nlabel = "K"\ncommand = "echo 1"\n',
        encoding="utf-8",
    )
    (tmp_path / "rules_only.toml").write_text(
        '[[rule]]\nsection = "os"\nkey = "ver"\nop = "<"\nvalue = 1\nmessage = "x"\n',
        encoding="utf-8",
    )
    (tmp_path / "broken.toml").write_text("[[rule]]\nid = \"x\"\n", encoding="utf-8")
    (tmp_path / "malformed.toml").write_text("это не TOML {{{", encoding="utf-8")

    original = path_resolver.get_collectors_dir
    path_resolver.get_collectors_dir = lambda: tmp_path
    try:
        c = InfoCollector()
        with caplog.at_level("WARNING"):
            built = c._build_collectors()
    finally:
        path_resolver.get_collectors_dir = original

    # Хороший коллектор загрузился, битые не помешали
    assert "тест" in built, f"хороший TOML не загрузился, получено: {sorted(built)}"

    warned = [r.getMessage() for r in caplog.records if "не загружен" in r.getMessage()]
    # Файлы с одними [[rule]] коллекторами не являются: они разбираются
    # TomlRuleChecker, и раньше попадали в лог как сломанные. Предуждать
    # следует только о негодном TOML.
    assert len(warned) == 1, (
        f"ожидалось предупреждение только о malformed.toml, получено: {warned}"
    )
    assert any("malformed.toml" in m for m in warned)
    assert not any("broken.toml" in m for m in warned)
    assert not any("rules_only.toml" in m for m in warned)


def test_silent_pass_absent_from_build_collectors():
    """Структурная проверка: в _build_collectors не должно быть голого pass."""
    import ast
    import inspect
    import textwrap

    from cashcontrol.core.info.info_manager import InfoCollector

    src = textwrap.dedent(inspect.getsource(InfoCollector._build_collectors))
    tree = ast.parse(src)
    bare = [
        n
        for n in ast.walk(tree)
        if isinstance(n, ast.ExceptHandler)
        and n.body
        and all(isinstance(b, ast.Pass) for b in n.body)
    ]
    assert not bare, (
        "в _build_collectors остался except: pass — сбой коллектора снова "
        "исчезнет молча"
    )


# ── инвариант снапшота ──────────────────────────────────────────────────

def test_snapshot_usability_helper():
    from cashcontrol.core.info.info_manager import CashInfoSnapshot

    mixed = CashInfoSnapshot(host="h")
    mixed.os.status = CollectionStatus.COMPLETE
    mixed.cpu.status = CollectionStatus.ERROR
    assert InfoCollector._snapshot_is_usable(mixed) is True

    all_bad = CashInfoSnapshot(host="h")
    for name in ("os", "cpu", "scanners"):
        getattr(all_bad, name).status = CollectionStatus.ERROR
    assert InfoCollector._snapshot_is_usable(all_bad) is False


@pytest.mark.parametrize("status", [CollectionStatus.TIMEOUT, CollectionStatus.ERROR])
def test_failed_sections_block_caching(status):
    from cashcontrol.core.info.info_manager import CashInfoSnapshot

    snap = CashInfoSnapshot(host="h")
    for name in ("os", "cpu", "scanners", "fiscal_printer"):
        getattr(snap, name).status = status
    assert InfoCollector._snapshot_is_usable(snap) is False


# ── 4. «Обновить» обязано перечитывать кассу ─────────────────────────────
#
# Корень расхождения, найденного на 172.18.105.97: значение на кассе
# поменяли, а приложение продолжало показывать прежнее. В логе — «Сбор
# завершён за 0.0 с» и ни одной команды на кассе.
#
# Кнопка «Обновить» переподключалась по-настоящему, но звала load_info() без
# force и получала из кэша тот же снимок. Оператор видел успешное
# переподключение и заключал, что данные перечитаны. Следом расходились
# панели: проверка problems не находила проблему, которой на кассе уже нет
# наоборот — не видела появившуюся.


def _widget_for_reconnect():
    """Виджет с заглушками: reconnect_to не должен доходить до сети."""
    from PySide6.QtWidgets import QWidget

    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    class _Vnc:
        state = "idle"

        def __init__(self):
            self._ip = "10.0.0.1"

    class _Label:
        def setText(self, *_a):
            ...

        def show(self):
            ...

    w = CashSessionWidget.__new__(CashSessionWidget)
    QWidget.__init__(w)
    w._connect_task = None
    w._info_task = None
    w._session = None
    w._vnc_widget = _Vnc()
    w._vnc_resume = False
    w._vnc_was_open = False
    w._ssh_was_down = False
    w._info_loaded = True
    w._loading = True
    w.loading_label = _Label()
    w._clear_sections = lambda: None
    w.start_connecting = lambda: None
    return w


async def test_reconnect_drops_the_cached_snapshot(qapp):
    """Переподключение сбрасывает снимок: кнопка «Обновить» читает заново."""
    from cashcontrol.gui import cash_session_widget as mod

    collector = InfoCollector()
    host = "10.0.0.7"
    collector._cache[host] = (0.0, "старый снимок")

    original = mod.get_info_collector
    mod.get_info_collector = lambda: collector
    try:
        widget = _widget_for_reconnect()
        await widget.reconnect_to(host)
    finally:
        mod.get_info_collector = original

    assert host not in collector._cache, (
        "кэш пережил переподключение: «Обновить» покажет прежние данные, "
        "а оператор будет считать, что касса перечитана"
    )


async def test_reconnect_keeps_other_hosts_cached(qapp):
    """Сбрасывается только своя касса: чужие вкладки не перечитываются."""
    from cashcontrol.gui import cash_session_widget as mod

    collector = InfoCollector()
    mine, other = "10.0.0.7", "10.0.0.8"
    collector._cache[mine] = (0.0, "мой")
    collector._cache[other] = (0.0, "чужой")

    original = mod.get_info_collector
    mod.get_info_collector = lambda: collector
    try:
        widget = _widget_for_reconnect()
        await widget.reconnect_to(mine)
    finally:
        mod.get_info_collector = original

    assert mine not in collector._cache
    assert other in collector._cache, "переподключение одной кассы не должно трогать другие"
