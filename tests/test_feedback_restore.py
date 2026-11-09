"""Всплывашка не должна уезжать под страницу, открытую позже.

Дефект: ``bar.raise_()`` в момент показа действует один раз. В редакторе БД
полоса «Подключено» приходит до того, как открыта таблица, страница
добавляется в стек позже полосы и перекрывает её. На экране это читалось как
«уведомление позади и сквозь таблицу рисуется».
"""

from __future__ import annotations

import pytest

pytest.importorskip("PySide6")

from PySide6.QtWidgets import QStackedWidget, QTabWidget, QWidget

from cashcontrol.gui import feedback


class _FakeBar:
    """Полоса, которая только считает подъёмы."""

    def __init__(self, parent):
        self._parent = parent
        self.raises = 0

    def parentWidget(self):
        return self._parent

    def raise_(self):
        self.raises += 1


@pytest.fixture
def stack_with_bar(qapp):
    stack = QStackedWidget()
    stack.addWidget(QWidget())
    bar = _FakeBar(stack)
    feedback._live["test-key"] = bar
    try:
        yield stack, bar
    finally:
        feedback._live.pop("test-key", None)


def test_bar_is_raised_again_after_page_switch(stack_with_bar):
    """Открытие страницы возвращает полосу наверх."""
    stack, bar = stack_with_bar
    feedback._watch_stack(stack)
    before = bar.raises

    stack.addWidget(QWidget(stack))
    stack.setCurrentIndex(1)

    assert bar.raises > before, "полоса осталась под новой страницей"


def test_page_added_without_switch_is_not_watched(stack_with_bar):
    """Добавление страницы без переключения сигнала не даёт.

    ``addWidget`` сам по себе текущую страницу не меняет, если она уже есть,
    и ``currentChanged`` не шлёт. Это известное ограничение, и оно записано
    здесь намеренно: держать его в тесте дешевле, чем обнаружить на кассе.
    """
    stack, bar = stack_with_bar
    feedback._watch_stack(stack)
    stack.addWidget(QWidget(stack))
    stack.setCurrentIndex(0)
    before = bar.raises

    stack.addWidget(QWidget(stack))
    stack.setCurrentIndex(0)

    assert bar.raises == before, (
        "ожидание пересмотрено: если Qt начал сообщать о добавлении страницы "
        "без смены текущей, ограничение можно снять"
    )


def test_watch_is_installed_once(stack_with_bar):
    stack, bar = stack_with_bar
    feedback._watch_stack(stack)
    feedback._watch_stack(stack)
    feedback._watch_stack(stack)
    before = bar.raises

    stack.addWidget(QWidget(stack))
    stack.setCurrentIndex(1)
    before = bar.raises

    stack.setCurrentIndex(0)
    stack.setCurrentIndex(1)

    # Два переключения, одна подписка: два подъёма. Три подписки дали бы
    # шесть — и каждый новый показ полосы добавлял бы обработчики заново.
    assert bar.raises - before == 2, "повторная подписка продублировала подъём"


def test_opening_a_tab_brings_the_bar_back(qapp):
    """Открытие таблицы выбирает вкладку, а выбор двигает текущую страницу.

    Именно этим закрывается полоса в редакторе БД: вкладка добавлена и
    сразу показана.
    """
    tabs = QTabWidget()
    tabs.addTab(QWidget(tabs), "первая")
    inner = tabs.findChild(QStackedWidget)
    assert inner is not None, "у QTabWidget должен быть внутренний стек"

    bar = _FakeBar(inner)
    feedback._live["test-tab"] = bar
    try:
        feedback._watch_stack(inner)
        before = bar.raises
        index = tabs.addTab(QWidget(tabs), "вторая")
        tabs.setCurrentIndex(index)
        assert bar.raises > before, "полоса ушла под открытую вкладку"
    finally:
        feedback._live.pop("test-tab", None)


def test_rearm_ignores_bars_of_other_windows(stack_with_bar):
    stack, _ = stack_with_bar
    other = QWidget()
    other_bar = _FakeBar(other)
    feedback._live["test-other"] = other_bar
    try:
        before = other_bar.raises
        feedback._rearm(stack)
        assert other_bar.raises == before, "поднята чужая полоса"
    finally:
        feedback._live.pop("test-other", None)
