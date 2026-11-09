"""Быстрые фильтры в редакторе БД: пустые значения без ручного SQL.

Задача, которую закрывают эти проверки. Незаполненные поля в кассовых
таблицах записываются двумя способами — ``NULL`` и ``''``, поэтому поиск
пропусков вручную требовал условия на каждую колонку. Быстрый переключатель
собирает его сам.

Отдельно проверяется склейка с фильтром и поиском: три условия соединяются
через ``AND``, и скобки обязаны сохранить приоритет операций, иначе запрос
меняет смысл молча.
"""

from __future__ import annotations

import pytest

pytest.importorskip("PySide6")

from cashcontrol.builtin.db_viewer.sql import (
    _quick_empty_where,
    _quick_filled_where,
    _search_where,
)


def _sql_text(composed) -> str:
    """Разобрать Composable в читаемый SQL.

    Та же схема, что в test_db_viewer_search: ``as_string`` требует живого
    соединения, а условие проверяется без базы.

    Листья psycopg2 различаются по типу ``_wrapped``: у ``SQL('(')`` это
    строка, у ``Identifier('id')`` — кортеж из имени. Строка отдаётся как
    есть, поэтому скобки и операторы видны в проверках буквально, а не как
    ``SQL('(')``.
    """
    def walk(node):
        inner = getattr(node, "_wrapped", None)
        if isinstance(inner, str):
            return inner
        if not isinstance(inner, (tuple, list)):
            return str(node)
        return "".join(walk(piece) for piece in inner)

    return walk(composed)


_COLS = [{"name": "id"}, {"name": "name"}, {"name": "note"}]


# ── условие «пустые» ────────────────────────────────────────────────


def test_empty_covers_null_and_blank_string():
    """Пропуск записывается и как NULL, и как '' — ищутся оба."""
    sql = _sql_text(_quick_empty_where(_COLS))

    assert "IS NULL" in sql
    assert "''" in sql, "пустая строка не попала в условие"


def test_empty_joins_columns_with_or():
    sql = _sql_text(_quick_empty_where(_COLS))
    assert sql.count(" OR ") == 5, (
        "три IS NULL и три сравнения со '' дают пять OR"
    )
    for name in ("id", "name", "note"):
        assert name in sql


def test_empty_is_limited_to_the_chosen_column():
    """Если поиск сужен до колонки, «пустые» смотрит в неё же."""
    sql = _sql_text(_quick_empty_where(_COLS, only_col="name"))

    assert "name" in sql
    assert "note" not in sql, "выбранная колонка должна ограничивать и быстрый фильтр"


def test_empty_casts_to_text():
    """Сравнение с '' нельзя делать на числах и датах.

    В кассовых таблицах есть колонки типа integer и timestamp, и запрос
    «col = ''» упал бы на первой же из них с «invalid input syntax» либо
    «operator does not exist». Приведение к тексту делает условие пригодным
    для любого типа.
    """
    assert "::text" in _sql_text(_quick_empty_where([{"name": "price"}]))


def test_empty_on_missing_columns_is_none():
    assert _quick_empty_where([]) is None


# ── условие «заполненные» ───────────────────────────────────────────


def test_filled_is_the_inverse_of_empty():
    sql = _sql_text(_quick_filled_where(_COLS))

    assert "IS NOT NULL" in sql
    assert "<>" in sql


def test_filled_on_missing_columns_is_none():
    assert _quick_filled_where([]) is None


def test_filled_wraps_each_column_in_parentheses():
    """Без скобок приоритет NOT ломает склейку через AND.

    ``a IS NOT NULL AND a <> '' AND b IS NOT NULL`` без внешних скобок на
    колонке читается как ``a IS NOT NULL AND a <> ('' AND b IS NOT NULL)``,
    то есть условие на b вырождается в NULL и строка не проходит никогда.
    """
    sql = _sql_text(_quick_filled_where(_COLS))
    assert "IS NOT NULL AND" in sql
    assert sql.startswith("("), "условие целиком должно быть в скобках"


# ── склейка с фильтром и поиском ────────────────────────────────────


def test_three_conditions_survive_and_joining():
    """Фильтр, поиск и быстрый фильтр — три независимых ограничения."""
    from psycopg2 import sql as pgsql

    combined = pgsql.SQL(" AND ").join([
        pgsql.SQL("{} > 10").format(pgsql.Identifier("id")),
        _search_where("DNS1", _COLS),
        _quick_empty_where(_COLS),
    ])
    sql = _sql_text(combined)

    assert sql.count(" AND ") >= 1
    assert "> 10" in sql
    assert "ILIKE" in sql
    assert "IS NULL" in sql


def test_quick_condition_reaches_the_query(monkeypatch):
    """Переключатель обязан доехать до базы, а не остаться в панели."""
    from cashcontrol.builtin.db_viewer import sql as sqlmod

    seen = []

    class _Cursor:
        def execute(self, query, *args, **kwargs):
            if not isinstance(query, str):
                seen.append(_sql_text(query))

        def fetchmany(self, n):
            return []

        def fetchone(self):
            return (0,)

    class _Conn:
        def cursor(self):
            return _Cursor()

    monkeypatch.setattr(sqlmod, "_load_meta", lambda *a, **k: {
        "columns": _COLS, "pk": ["id"], "estimated": 5})

    sqlmod._load_page(_Conn(), None, "catalog", "t", 100, 0, None,
                      "", "", None, "empty")

    assert seen, "запрос не выполнен"
    assert any("IS NULL" in q for q in seen), "условие не попало в запрос"


def test_no_quick_condition_without_a_choice(monkeypatch):
    """Без переключателя запрос не меняется — лишних условий быть не должно."""
    from cashcontrol.builtin.db_viewer import sql as sqlmod

    seen = []

    class _Cursor:
        def execute(self, query, *args, **kwargs):
            if not isinstance(query, str):
                seen.append(_sql_text(query))

        def fetchmany(self, n):
            return []

        def fetchone(self):
            return (0,)

    class _Conn:
        def cursor(self):
            return _Cursor()

    monkeypatch.setattr(sqlmod, "_load_meta", lambda *a, **k: {
        "columns": _COLS, "pk": ["id"], "estimated": 5})

    sqlmod._load_page(_Conn(), None, "catalog", "t", 100, 0, None,
                      "", "", None, None)

    assert seen, "запрос не выполнен"
    assert not any("IS NULL" in q for q in seen)


# ── панель данных ───────────────────────────────────────────────────


@pytest.fixture
def panel(qapp, qtbot):
    from cashcontrol.builtin.db_viewer.data_panel import _DataPanel

    p = _DataPanel(lambda: None, "postgres", "catalog", "t")
    qtbot.addWidget(p)
    p._meta = {"columns": _COLS, "pk": ["id"]}
    return p


def test_toggle_sends_the_filter(panel, monkeypatch):
    calls = []
    monkeypatch.setattr(panel, "reload", lambda: calls.append(panel._quick))

    panel._chk_empty.setChecked(True)

    assert calls == ["empty"], "переключатель не ушёл в запрос"
    assert panel._page == 1, "результат фильтра должен начинаться с первой страницы"


def test_untoggle_clears_the_filter(panel, monkeypatch):
    monkeypatch.setattr(panel, "reload", lambda: None)

    panel._chk_empty.setChecked(True)
    panel._chk_empty.setChecked(False)

    assert panel._quick is None


def test_reset_also_clears_the_quick_filter(panel, monkeypatch):
    """«Сброс» снимает всё, иначе оператор видит кусок таблицы и не понимает
    почему."""
    monkeypatch.setattr(panel, "reload", lambda: None)

    panel._filter_edit.setText("id > 10")
    panel._chk_empty.setChecked(True)
    panel.reset_filter()

    assert panel._filter_text == ""
    assert panel._quick is None
    assert not panel._chk_empty.isChecked()


def test_quick_filter_marks_the_count_as_found(panel):
    """При активном фильтре надпись «строк (оценка)» врёт: считает точно."""
    panel._quick = "empty"
    panel._total = 7
    panel._update_pagination()
    assert "Найдено" in panel._lbl_total.text()

    panel._quick = None
    panel._update_pagination()
    assert "оценка" in panel._lbl_total.text()


# ── кнопка удаления ─────────────────────────────────────────────────


def test_delete_button_carries_a_label(panel):
    """Корзина без подписи не читается: «удалить строки» и «удалить
    таблицу» выглядят одинаково."""
    assert panel._btn_delete.text(), "у кнопки удаления нет подписи"
    assert "Удалить" in panel._btn_delete.text()
    assert not panel._btn_delete.icon().isNull(), "иконка при этом осталась"
