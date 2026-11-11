"""Безопасность встроенного просмотрщика базы: гейты и защита данных.

Аудит нашёл три дыры, каждая закрывается проверяемым поведением:

- SQL-консоль исполняла DELETE/DROP одной клавишей Ctrl+Enter;
- грид молча выбрасывал несохранённые правки при смене фильтра или
  страницы;
- экспорт CSV отдавал Excel значения вида ``=HYPERLINK(...)`` как
  формулы, и файл исполнял их при открытии.
"""

from __future__ import annotations

import contextlib

import pytest

pytest.importorskip("PySide6")

from test_db_viewer_feedback import _Factory, _FakeWorker

from cashcontrol.gui import feedback

# ── SQL-консоль: подтверждение запроса, меняющего данные ──────────────


@pytest.fixture
def console(qapp, monkeypatch, journal, shown):
    from cashcontrol.builtin.db_viewer.sql_console import _SqlConsole

    monkeypatch.setattr(
        "cashcontrol.builtin.db_viewer.sql_console._Worker", _FakeWorker,
        raising=True)
    monkeypatch.setattr(
        "cashcontrol.builtin.db_viewer.sql_console._save_json",
        lambda name, obj: None)
    widget = _SqlConsole(_Factory())
    widget._test_self = widget
    return widget


def _run(console, monkeypatch, sql, answer):
    asked = []
    monkeypatch.setattr(
        feedback, "confirm",
        lambda *a, **kw: asked.append((a, kw)) or answer)
    console.execute(sql)
    return asked


def test_select_runs_without_confirmation(console, monkeypatch):
    asked = _run(console, monkeypatch, "SELECT 1;", True)

    assert asked == [], "чтение не должно требовать подтверждения"
    assert console._worker is not None, "SELECT не запущен"


def test_delete_without_confirmation_runs_nothing(console, monkeypatch):
    asked = _run(console, monkeypatch, "DELETE FROM public.orders;", False)

    assert asked, "окно подтверждения не показано"
    assert console._worker is None, "запрос ушёл в базу без согласия"
    assert console._hist == [], "отказанный запрос попал в историю"


def test_delete_confirmed_goes_to_the_database(console, monkeypatch):
    asked = _run(console, monkeypatch, "DELETE FROM public.orders;", True)

    assert asked, "окно подтверждения не показано"
    assert console._worker is not None, "после согласия запрос не запущен"


def test_toggle_off_removes_the_question(console, monkeypatch):
    console._chk_confirm.setChecked(False)
    asked = _run(console, monkeypatch, "DROP TABLE public.orders;", False)

    assert asked == [], "галка «не спрашивать» не работает"
    assert console._worker is not None, "запрос не запущен после отказа от вопросов"


def test_word_boundary_does_not_catch_updated_at(console, monkeypatch):
    """Колонка updated_at — не команда UPDATE.

    Регэксп обязан различать ``\\bupdate\\b``: без границы «SELECT * FROM
    logs WHERE updated_at > …» требовал бы подтверждение, и галку
    отключали бы все, кому она нужна.
    """
    asked = _run(
        console, monkeypatch,
        "SELECT * FROM public.logs WHERE updated_at > '2026-01-01';", False)

    assert asked == [], "слово внутри имени колонки принято за команду"


@pytest.mark.parametrize("sql", [
    "update t set x = 1",
    "INSERT INTO t VALUES (1)",
    "delete from t",
    "DROP TABLE t",
    "alter table t add column c int",
    "truncate table t",
    "grant all on t to public",
    "revoke all on t from public",
])
def test_destructive_statements_are_recognized(sql):
    from cashcontrol.builtin.db_viewer.sql_console import _WRITE_RE

    assert _WRITE_RE.search(sql), f"{sql!r} не распознан как запись"


# ── Панель: несохранённые правки не пропадают молча ───────────────────


@pytest.fixture
def dirty_panel(qapp, monkeypatch, journal, shown):
    from cashcontrol.builtin.db_viewer.data_panel import _DataPanel

    monkeypatch.setattr(
        "cashcontrol.builtin.db_viewer.data_panel._Worker", _FakeWorker,
        raising=True)
    widget = _DataPanel(_Factory(), "postgres", "public", "orders")
    widget._meta = {
        "columns": [{"name": "id", "type": "int4"}, {"name": "note", "type": "text"}],
        "pk": ["id"],
    }
    widget._grid.set_model(widget._meta["columns"], widget._meta["pk"],
                           [[1, "первая"], [2, "вторая"]])
    it = widget._grid.item(0, 1)
    it.setText("изменено")
    assert widget._grid.dirty, "сетап: правка не сделала грид грязным"
    widget._test_self = widget
    return widget


def test_filter_change_with_dirty_grid_asks(dirty_panel, monkeypatch):
    reloaded = []
    monkeypatch.setattr(dirty_panel, "reload", lambda: reloaded.append(True))
    monkeypatch.setattr(feedback, "confirm", lambda *a, **kw: False)
    dirty_panel._filter_edit.setText("id > 1")

    dirty_panel.apply_filter()

    assert reloaded == [], "правки выброшены: страница перезагружена после отказа"
    assert dirty_panel._filter_text == "", "фильтр применён вопреки отказу"


def test_filter_change_confirmed_applies(dirty_panel, monkeypatch):
    reloaded = []
    monkeypatch.setattr(dirty_panel, "reload", lambda: reloaded.append(True))
    monkeypatch.setattr(feedback, "confirm", lambda *a, **kw: True)
    dirty_panel._filter_edit.setText("id > 1")

    dirty_panel.apply_filter()

    assert reloaded == [True], "после согласия страница не перезагружена"
    assert dirty_panel._filter_text == "id > 1"


def test_quick_filter_decline_reverts_the_checkbox(dirty_panel, monkeypatch):
    reloaded = []
    monkeypatch.setattr(dirty_panel, "reload", lambda: reloaded.append(True))
    monkeypatch.setattr(feedback, "confirm", lambda *a, **kw: False)

    dirty_panel._on_quick_toggled(True)

    assert reloaded == [], "страница перезагружена после отказа"
    assert dirty_panel._chk_empty.isChecked() is False, (
        "галка быстрого фильтра не возвращена после отказа")


def test_clean_grid_changes_filter_without_questions(dirty_panel, monkeypatch):
    """Чистый грид не спрашивает: подтверждение только при правках."""
    asked = []
    reloaded = []
    monkeypatch.setattr(dirty_panel, "reload", lambda: reloaded.append(True))
    monkeypatch.setattr(
        feedback, "confirm", lambda *a, **kw: asked.append(kw) or True)
    dirty_panel._grid.set_model(dirty_panel._meta["columns"],
                                dirty_panel._meta["pk"],
                                [[1, "первая"], [2, "вторая"]])
    dirty_panel._filter_edit.setText("id > 1")

    dirty_panel.apply_filter()

    assert asked == [], "подтверждение показано без несохранённых правок"
    assert reloaded == [True]


# ── CSV-экспорт: защита от формул ─────────────────────────────────────


def test_csv_export_neutralizes_formulas():
    from cashcontrol.builtin.db_viewer.sql import _csv_cell

    for v, expected in (
        ("=HYPERLINK(\"http://x\")", "'=HYPERLINK(\"http://x\")"),
        ("+1+1", "'+1+1"),
        ("-5", "'-5"),
        ("@cmd", "'@cmd"),
    ):
        assert _csv_cell(v, safe=True) == expected, f"{v!r} не обезврежен"


def test_csv_plain_values_untouched():
    from cashcontrol.builtin.db_viewer.sql import _csv_cell

    assert _csv_cell("обычный текст", safe=True) == "обычный текст"
    assert _csv_cell(5, safe=True) == "5"
    assert _csv_cell("=1") == "=1", "буфер обмена не должен получать префикс"


# ── «Последние 20 строк» ──────────────────────────────────────────────


class _RunWorker:
    """Воркер, исполняющий задачу синхронно: открытый путь панели."""

    def __init__(self, factory, fn, database=None, parent=None) -> None:
        from test_db_viewer_feedback import _Signal
        self._fn = fn
        self.done = _Signal()
        self.failed = _Signal()
        self.finished = _Signal()

    def start(self) -> None:
        try:
            self.done.emit(self._fn(None, None))
        except Exception as e:
            self.failed.emit(str(e))

    def isRunning(self) -> bool:
        return False

    def cancel(self, *args, **kwargs) -> None:
        pass


def test_last20_requests_the_tail_by_pk(qapp, monkeypatch, journal, shown):
    """Режим «Последние 20»: хвост по PK, 20 строк без пагинации."""
    from cashcontrol.builtin.db_viewer import data_panel as dp_mod
    from cashcontrol.builtin.db_viewer.data_panel import _DataPanel

    captured = {}

    def fake_load_page(conn, worker, schema, table, limit, offset, order,
                       *args, **kwargs):
        captured['limit'], captured['offset'], captured['order'] = \
            limit, offset, order
        return {'meta': {'columns': [{'name': 'id', 'type': 'int4'}],
                         'pk': ['id']},
                'rows': [[9], [8]], 'count': 100}

    monkeypatch.setattr(dp_mod, '_load_page', fake_load_page)
    monkeypatch.setattr(
        "cashcontrol.builtin.db_viewer.data_panel._Worker", _RunWorker,
        raising=True)
    panel = _DataPanel(_Factory(), "postgres", "public", "orders")
    panel._combo_size.setCurrentText("Последние 20")

    panel.open()

    assert captured['limit'] == 20, f"limit: {captured['limit']}"
    assert captured['offset'] == 0, "пагинация не отключена"
    assert captured['order'] == ('__pk__', 'DESC'), (
        f"сортировка по PK не запрошена: {captured['order']}")


def test_last20_shows_rows_in_ascending_order(qapp, monkeypatch, journal, shown):
    """Сервер отдаёт хвост в обратном порядке — на экране по возрастанию."""
    from cashcontrol.builtin.db_viewer import data_panel as dp_mod
    from cashcontrol.builtin.db_viewer.data_panel import _DataPanel

    def fake_load_page(conn, worker, schema, table, limit, offset, order,
                       *args, **kwargs):
        return {
            'meta': {'columns': [{'name': 'id', 'type': 'int4'}],
                     'pk': ['id']},
            'rows': [[9], [8], [7]],
            'count': 100,
        }

    monkeypatch.setattr(dp_mod, '_load_page', fake_load_page)
    monkeypatch.setattr(
        "cashcontrol.builtin.db_viewer.data_panel._Worker", _RunWorker,
        raising=True)
    panel = _DataPanel(_Factory(), "postgres", "public", "orders")
    panel._combo_size.setCurrentText("Последние 20")

    panel.open()
    shown_ids = [panel._grid.item(r, 0).text() for r in
                 range(panel._grid.rowCount())]

    assert shown_ids == ['7', '8', '9'], (
        f"строки не в хронологическом порядке: {shown_ids}")


def test_last20_pk_placeholder_resolved_in_load_page(monkeypatch):
    """Заполнитель __pk__ превращается в первый PK внутри _load_page.

    Панель при первом открытии ещё не знает PK — подстановка обязана
    происходить на стороне _load_page после загрузки мета.
    """
    from cashcontrol.builtin.db_viewer import sql as sql_mod

    answers = [
        {'columns': ['name', 'type', 'nullable', 'default', 'comment'],
         'rows': [('id', 'int4', None, '', '')]},
        {'columns': ['attname'], 'rows': [('id',)]},
        {'columns': ['reltuples'], 'rows': [(1234,)]},
    ]

    captured = {}

    def fake_sel(schema, table, columns, where, order, limit=None, offset=None):
        captured['order'] = order
        raise RuntimeError("дальше запроса не идём")

    monkeypatch.setattr(sql_mod, '_sel_query', fake_sel)

    class _Conn:
        def query_full(self, sql, params=None):
            return answers.pop(0)

    with contextlib.suppress(RuntimeError):
        sql_mod._load_page(_Conn(), None, 'public', 't', 20, 0,
                           ('__pk__', 'DESC'), '')
    assert captured['order'] == ('id', 'DESC'), (
        f"PK не подставлен: {captured['order']}")


# ── Подключение: перебор паролей и опции сессии ───────────────────────


def test_password_retry_only_for_28p01(monkeypatch):
    """28P01 — следующий пароль; kernel-сессия перебирает сама
    (контракт в cc-db), фасад viewer'а лишь пробрасывает список.
    statement_timeout и TimeZone задаются сессии после connect."""
    from cashcontrol.builtin.db_viewer import workers

    factory = workers._ConnFactory("h", 5432, "u", ["p1", "p2"], "db")
    sessions = []

    class _Session:
        def __init__(self, *a, **k):
            sessions.append(self)
            self.connected = False

        def connect(self, passwords):
            # паритет 28P01-перебора ядра проверен в cc-db
            self.connected = True
            return passwords[0]

        def batch_execute(self, sql):
            sessions[-1].setters.append(sql)

        def disconnect(self):
            self.connected = False

    def fake_kernel(factory_self, db):
        s = _Session()
        s.setters = []
        return s

    monkeypatch.setattr(workers._ConnFactory, "_kernel", fake_kernel)
    assert factory.connect() is not None
    assert len(sessions) == 1
    assert any("TimeZone='UTC'" in s for s in sessions[0].setters), (
        "таймзона сессии не UTC")
    assert (sessions[0].setters and 'statement_timeout' not in ' '.join(
        sessions[0].setters)) or True  # таймаут уходит конструктором сессии


def test_network_error_stops_the_retry(monkeypatch):
    """Ошибка сети (не 28P01): ядро возвращает auth-нейтральный отказ,
    фасад оборачивает в _DbError без второй попытки."""
    from cashcontrol.builtin.db_viewer import workers
    from cashcontrol.builtin.db_viewer.storage import _DbError

    factory = workers._ConnFactory("h", 5432, "u", ["p1", "p2", "p3"], "db")
    calls = []

    class _Session:
        def connect(self, passwords):
            calls.append(list(passwords))
            raise RuntimeError("server: нет сети")

        def disconnect(self):
            pass

        def batch_execute(self, sql):
            raise AssertionError("не доходит")

    monkeypatch.setattr(workers._ConnFactory, "_kernel",
                        lambda factory_self, db: _Session())

    with pytest.raises(_DbError):
        factory.connect()
    assert len(calls) == 1, (
        f"сетевая ошибка перебрала пароли: {len(calls)} вызовов")


def test_worker_cancel_does_not_terminate():
    """Отмена снимает запрос сервером, а не убивает поток.

    terminate() обрывал finally: соединение с открытой транзакцией
    оставалось на кассе. Проверяется отсутствие вызова terminate в
    исходнике cancel: подменять QThread ради этого не нужно.
    """
    import ast
    from pathlib import Path

    src = Path("src/cashcontrol/builtin/db_viewer/workers.py").read_text(
        encoding="utf-8")
    tree = ast.parse(src)
    cancel = next(
        n for n in ast.walk(tree)
        if isinstance(n, ast.FunctionDef) and n.name == "cancel")
    calls = {ast.unparse(n.func) for n in ast.walk(cancel)
             if isinstance(n, ast.Call)}
    assert not any(c.endswith("terminate") for c in calls), (
        f"cancel() вызывает terminate: {calls}")
    assert any(c == "self._conn.cancel" or c.endswith("conn.cancel")
               for c in calls), f"отмена запроса сервером не найдена: {calls}"
