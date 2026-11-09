"""Каркас окна редактора БД: всё, что построено, должно быть подключено.

Дефект, который закрывает этот файл: при переделке шапки потерялась строка
``root.addLayout(top)``. Разметка продолжала строиться, но к окну не
подключалась — шапка лежала отдельным виджетом в левом верхнем углу поверх
всего остального. Выглядело как «поплыло всё», и глазами находилось медленно.

Проверка построена на исходнике, а не на экземпляре: виджет при создании
подключается к базе, и поднимать её ради проверки раскладки незачем.
"""

from __future__ import annotations

import ast
import inspect
from pathlib import Path

import pytest

pytest.importorskip("PySide6")

from cashcontrol.builtin.db_viewer import widget as widget_mod

SRC = Path(inspect.getfile(widget_mod))


def _init_source() -> str:
    return inspect.getsource(widget_mod.PostgresToolWidget.__init__)


def test_header_is_attached_to_the_window():
    """Шапка обязана быть в корневом layout, а не лежать рядом с ним.

    Шапка — виджет top_widget (полоса навигации с тонированным фоном,
    как nav в pgweb): раскладка строится внутри него, сам он подключается
    к корню.
    """
    src = _init_source()
    assert "root.addWidget(top_widget)" in src, (
        "шапка строится, но не добавлена в корневой layout — она окажется "
        "отдельным виджетом в углу окна"
    )


def test_every_built_section_is_attached():
    """Всё, что названо в __init__, должно попасть в layout.

    Считаем и строим, и подключаем: расхождение означает, что кусок интерфейса
    существует, но на экране его нет.
    """
    src = _init_source()
    built = {
        "top": "QHBoxLayout()" in src or "QVBoxLayout()" in src,
        "self._split": "QSplitter(" in src,
        "self._console": "_SqlConsole(" in src,
        "self._status": "QStatusBar(" in src,
    }
    attached = {
        "top": "root.addWidget(top_widget)" in src,
        "self._split": "root.addWidget(self._split" in src,
        "self._console": "root.addWidget(self._console" in src,
        "self._status": "root.addWidget(self._status" in src,
    }
    for name, is_built in built.items():
        if is_built:
            assert attached[name], (
                f"{name} построен, но не подключён к корневому layout"
            )


def test_root_layout_holds_all_four_sections():
    """В корневом layout ровно четыре секции: шапка, сплиттер, консоль, статус."""
    tree = ast.parse(SRC.read_text(encoding="utf-8"))
    fn = next(
        node
        for node in ast.walk(tree)
        if isinstance(node, ast.FunctionDef) and node.name == "__init__"
    )
    src = ast.unparse(fn)
    added = src.count("root.addLayout(") + src.count("root.addWidget(")
    assert added == 4, f"в корневой layout попадает {added} секций вместо 4"


def test_no_widget_is_created_without_a_parent_argument():
    """Виджеты создаются с родителем — иначе они переживут окно.

    Разбирается дерево, а не текст: у ``QStackedWidget(self._split)`` есть
    родитель, хотя подстроки ``self)`` в строке нет.
    """
    tree = ast.parse(SRC.read_text(encoding="utf-8"))
    fn = next(
        node
        for node in ast.walk(tree)
        if isinstance(node, ast.FunctionDef) and node.name == "__init__"
    )
    checked = 0
    for node in ast.walk(fn):
        if not isinstance(node, ast.Assign) or node.value.__class__.__name__ != "Call":
            continue
        target = node.value.func
        if not isinstance(target, ast.Name) or not target.id.endswith("Widget"):
            continue
        if node.targets and isinstance(node.targets[0], ast.Attribute):
            checked += 1
            assert node.value.args, (
                f"{node.targets[0].attr} создан без родителя: "
                f"{target.id}() переживёт окно"
            )
    assert checked >= 2, f"проверено всего {checked} созданий виджетов"
