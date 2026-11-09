# Единый стиль обратной связи — план реализации

> **Для агентных исполнителей:** ОБЯЗАТЕЛЬНЫЙ ПОД-НАВЫК: используйте
> `superpowers:subagent-driven-development` (рекомендуется) или
> `superpowers:executing-plans` для выполнения этого плана по задачам.
> Шаги отмечены чекбоксами (`- [ ]`) для отслеживания.

**Цель:** свести 86 мест обратной связи в 19 файлах к двум вызовам — `notify` и `confirm` — и привести все всплывашки к одному виду и поведению.

**Архитектура:** журнал (`notification_manager.py`) остаётся чистой логикой без Qt и получает валидацию уровня. Новый модуль `feedback.py` содержит всё знание о Qt: создание InfoBar, единая позиция, время жизни по уровням, склейка повторов, модальные окна. Вызывающие места перестают решать, записать ли событие и куда показать вспышку.

**Стек:** Python 3.12, PySide6, qfluentwidgets (InfoBar, MessageBox), pytest.

**Спека:** `docs/superpowers/specs/2026-09-30-unified-feedback-design.md`

## Глобальные ограничения

- Версия проекта `3.8.5` не меняется. Ни `version.txt`, ни `pyproject.toml`, ни `CashControl.iss` не трогаются.
- Коммиты не выполняются без явной команды пользователя (указано 2026-09-30). Каждая задача заканчивается прогоном тестов и показом результата.
- Линукс-специфичный код не трогаем.
- Windows — целевая платформа, приоритет у `.exe`.
- Точка входа приложения: `python -m cashcontrol.main`.
- Проверка перед сдачей задачи: `.venv\Scripts\python.exe -m ruff check src tests` и `.venv\Scripts\python.exe -m pytest -q -p no:cacheprovider`.
- Уровни уведомлений — ровно `info`, `success`, `warning`, `error`.
- Время жизни: info и success — 4000 мс, warning — 7000 мс, error — липкая (`duration = -1`).
- Окно склейки повторов — 5000 мс.
- `confirm` вызывается только из обработчика Qt-слота, никогда из asyncio-колбэка: `exec()` внутри задачи роняет вложенный Qt-цикл, след чего есть в `terminal/ui/main_window.py:387-390`.

## Структура файлов

| Файл | Ответственность | Статус |
|---|---|---|
| `src/cashcontrol/gui/notification_manager.py` | Журнал: `Level`, `normalize_level`, `Notification`, `record`. Без Qt-виджетов | изменяется |
| `src/cashcontrol/gui/feedback.py` | Публичный API: `notify`, `confirm`. Единственное место в проекте, где живёт знание о Qt для обратной связи | создаётся |
| `src/cashcontrol/gui/status_bar.py` | Панель журнала: та же шкала, цвет уровня на строку, русские кнопки очистки | изменяется |
| `tests/test_feedback.py` | Юнит-тесты журнала и склейки без Qt | создаётся |
| `tests/test_feedback_widgets.py` | Тесты виджета: создание, липкость, счётчик | создаётся |
| `tests/test_feedback_guards.py` | Сторожевые тесты, запрещающие возврат к старым путям | создаётся |

Промежуточные файлы, которые правятся по задачам 4–9, перечислены в самих задачах.

---

### Задача 1: Уровни в журнале

**Файлы:**
- Изменить: `src/cashcontrol/gui/notification_manager.py`
- Тест: `tests/test_feedback.py`

**Интерфейсы:**
- Потребляет: ничего.
- Производит: `Level`, `normalize_level(value) -> Level`, `NotificationManager.record(message, level=Level.INFO, *, title="") -> Notification`.

- [ ] **Шаг 1: Написать падающий тест**

Создать `tests/test_feedback.py`:

```python
"""Журнал принимает четыре уровня и не даёт тихой опечатки."""

from __future__ import annotations

from cashcontrol.gui.notification_manager import (
    Level,
    NotificationManager,
    normalize_level,
)


def _fresh() -> NotificationManager:
    manager = NotificationManager()
    manager.clear()
    return manager


def test_all_four_levels_are_accepted():
    manager = _fresh()
    for level in ("info", "success", "warning", "error"):
        n = manager.record("проверка", level=level)
        assert n.level is Level(level)


def test_unknown_level_becomes_info_and_is_logged(caplog):
    with caplog.at_level("WARNING", logger="cashcontrol"):
        result = normalize_level("sucess")
    assert result is Level.INFO
    assert any("sucess" in r.getMessage() for r in caplog.records)


def test_level_enum_is_a_string_for_palette_lookup():
    assert Level.ERROR == "error"


def test_record_appends_newest_first():
    manager = _fresh()
    manager.record("первое")
    manager.record("второе")
    assert [n.message for n in manager.get_all()] == ["второе", "первое"]


def test_record_returns_entry_with_id_and_title():
    manager = _fresh()
    n = manager.record("сбор данных", Level.INFO, title="Сбор данных")
    assert n.id > 0
    assert n.title == "Сбор данных"
    assert n.timestamp is not None
```

- [ ] **Шаг 2: Убедиться, что тест падает**

Запустить: `.venv\Scripts\python.exe -m pytest tests\test_feedback.py -q -p no:cacheprovider`

Ожидание: `ImportError` на `normalize_level` — функции ещё нет.

- [ ] **Шаг 3: Реализовать**

Переписать `src/cashcontrol/gui/notification_manager.py` целиком:

```python
"""Журнал уведомлений: всё, что сообщили пользователю, остаётся здесь.

Модуль не знает про Qt-виджеты. За показ отвечает
``cashcontrol.gui.feedback``; сюда попадает только запись.
"""

from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime
from enum import StrEnum

from PySide6.QtCore import QObject, Signal

from cashcontrol.infrastructure.audit_logger import get_logger

logger = get_logger()


class Level(StrEnum):
    """Четыре уровня. ``StrEnum``, а не ``Enum``: палитра и журнал панели
    сравнивают уровень со строкой."""

    INFO = "info"
    SUCCESS = "success"
    WARNING = "warning"
    ERROR = "error"


def normalize_level(value: str | Level) -> Level:
    """Привести уровень к :class:`Level`.

    Раньше ``notify`` принимал любую строку, и опечатка ``sucess`` молча
    показывалась как ``info`` — с неверным цветом и без следа в логе.
    """
    if isinstance(value, Level):
        return value
    try:
        return Level(str(value).strip().lower())
    except ValueError:
        logger.warning(f"Неизвестный уровень уведомления {value!r}, показан как info")
        return Level.INFO


@dataclass(frozen=True)
class Notification:
    id: int
    timestamp: datetime
    level: Level
    message: str
    title: str = ""


class NotificationManager(QObject):
    """Хранит записи и отдаёт их панели через ``notification_added``."""

    notification_added = Signal(object)

    _instance: NotificationManager | None = None
    _counter: int = 0

    @classmethod
    def instance(cls) -> NotificationManager:
        if cls._instance is None:
            cls._instance = NotificationManager()
        return cls._instance

    @classmethod
    def _next_id(cls) -> int:
        cls._counter += 1
        return cls._counter

    def record(
        self,
        message: str,
        level: str | Level = Level.INFO,
        *,
        title: str = "",
    ) -> Notification:
        """Добавить запись в журнал и отдать её панели."""
        n = Notification(
            id=self._next_id(),
            timestamp=datetime.now(),
            level=normalize_level(level),
            message=message,
            title=title,
        )
        self._notifications.append(n)
        self.notification_added.emit(n)
        return n

    def notify(self, message: str, level: str | Level = Level.INFO) -> None:
        """Устаревший вход. Удаляется в задаче 10 после миграции вызовов."""
        self.record(message, level)

    def get_all(self) -> list[Notification]:
        return list(reversed(self._notifications))

    def clear(self) -> None:
        self._notifications.clear()

    def __init__(self) -> None:
        super().__init__()
        self._notifications: list[Notification] = []


def get_notification_manager() -> NotificationManager:
    return NotificationManager.instance()
```

- [ ] **Шаг 4: Проверить, что тест проходит**

Запустить: `.venv\Scripts\python.exe -m pytest tests\test_feedback.py -q -p no:cacheprovider`

Ожидание: `10 passed` (пять из журнала, пять из склейки).

- [ ] **Шаг 5: Общий прогон**

Запустить полный `pytest`. Ожидание: без новых падений. Панель использует только `n.message` и `n.level` (`status_bar.py:169-171`), а `Level` — подстрока, поэтому она не сломается.

---

### Задача 2: `feedback.py` — единые всплывашки

**Файлы:**
- Создать: `src/cashcontrol/gui/feedback.py`
- Тест: `tests/test_feedback.py` (дополнить), `tests/test_feedback_widgets.py`

**Интерфейсы:**
- Потребляет: `Level`, `normalize_level`, `NotificationManager.record` из задачи 1.
- Производит: `notify(message, level=Level.INFO, *, title="", parent=None)`, `confirm(title, text, *, parent=None, destructive=False) -> bool`, константы `DURATION_MS`, `COALESCE_MS`, `TOAST_POSITION`.

- [ ] **Шаг 1: Написать падающие тесты склейки**

Дописать в `tests/test_feedback.py`:

```python
from cashcontrol.gui.feedback import Coalescer


def test_same_text_within_window_bumps_counter():
    c = Coalescer(window_ms=5000)
    assert c.bump("перезагрузка", "error") == 1
    assert c.bump("перезагрузка", "error") == 2
    assert c.bump("перезагрузка", "error") == 3


def test_different_text_is_separate():
    c = Coalescer(window_ms=5000)
    assert c.bump("одно", "error") == 1
    assert c.bump("другое", "error") == 1


def test_different_level_is_separate():
    c = Coalescer(window_ms=5000)
    assert c.bump("текст", "error") == 1
    assert c.bump("текст", "info") == 1


def test_counter_resets_after_window(monkeypatch):
    c = Coalescer(window_ms=5000)
    now = [1000.0]
    monkeypatch.setattr("cashcontrol.gui.feedback.time.monotonic", lambda: now[0])
    assert c.bump("текст", "info") == 1
    now[0] += 4000
    assert c.bump("текст", "info") == 2
    now[0] += 6000  # с последнего показа прошло 6 секунд, окно истекло
    assert c.bump("текст", "info") == 1


def test_first_show_has_no_counter():
    """Счётчик появляется только со второго показа."""
    c = Coalescer(window_ms=5000)
    assert c.bump("текст", "info") == 1
```

- [ ] **Шаг 2: Убедиться, что тест падает**

Запустить `.venv\Scripts\python.exe -m pytest tests\test_feedback.py -q -p no:cacheprovider`.

Ожидание: `ModuleNotFoundError: No module named 'cashcontrol.gui.feedback'`.

- [ ] **Шаг 3: Реализовать `feedback.py`**

Создать `src/cashcontrol/gui/feedback.py`:

```python
"""Единая обратная связь: журнал плюс всплывашка одним вызовом.

Раньше обратная связь была в семи местах: ``InfoBar`` напрямую, свой
``_toast`` в db_viewer, ``QMessageBox`` из Qt, ``MessageBox`` из
qfluentwidgets, ``showMessage`` в чужой статус-бар. Вспышки появлялись
в разных углах и в разное время, а в журнал панели попадали только
20 мест вызова из 86.

Здесь одна функция ``notify`` делает обе половины: пишет в журнал и
показывает. Забыть журнал конструктивно нельзя.

Второй вызов — ``confirm``, для мест, где нужен ответ пользователя.
Он остаётся модальным и в журнал не пишет: отказ от подтверждения —
действие пользователя, ему принадлежит ``HistoryManager``.
"""

from __future__ import annotations

import time
from typing import TYPE_CHECKING

from qfluentwidgets import InfoBar, InfoBarIcon, InfoBarPosition, MessageBox

from cashcontrol.gui.notification_manager import (
    Level,
    get_notification_manager,
    normalize_level,
)

if TYPE_CHECKING:
    from PySide6.QtWidgets import QWidget

# Позиция одна на всё приложение. Раньше здесь стояло значение, которого
# нет в enum qfluentwidgets: обращение к нему давало AttributeError, и
# вспышка тулбара не появлялась вовсе. Значение нужно проверить глазами —
# не перекрыта ли панель вкладок; см. задачу 10.
TOAST_POSITION = InfoBarPosition.TOP_RIGHT

# Время жизни по уровню. Отрицательное значение отключает автоскрытие.
DURATION_MS: dict[Level, int] = {
    Level.INFO: 4000,
    Level.SUCCESS: 4000,
    Level.WARNING: 7000,
    Level.ERROR: -1,
}

# Окно склейки: одинаковый текст в пределах этого времени не плодит
# полоски, а увеличивает счётчик.
COALESCE_MS = 5000

_ICONS: dict[Level, InfoBarIcon] = {
    Level.INFO: InfoBarIcon.INFORMATION,
    Level.SUCCESS: InfoBarIcon.SUCCESS,
    Level.WARNING: InfoBarIcon.WARNING,
    Level.ERROR: InfoBarIcon.ERROR,
}


class Coalescer:
    """Считает повторы одинакового сообщения в окне ``window_ms``."""

    def __init__(self, window_ms: int = COALESCE_MS) -> None:
        self._window_ms = window_ms
        self._seen: dict[tuple[str, str], tuple[float, int]] = {}

    def bump(self, text: str, level: str) -> int:
        """Вернуть счётчик для ``text``/``level``, создав запись при первом."""
        key = (text, str(level))
        now = time.monotonic()
        previous = self._seen.get(key)
        if previous is not None and (now - previous[0]) * 1000 < self._window_ms:
            count = previous[1] + 1
        else:
            count = 1
        self._seen[key] = (now, count)
        return count


_coalescer = Coalescer()
# Живые полоски: ключ -> виджет. Нужны, чтобы при повторе обновить текст
# вместо создания второй полоски. Удаление полоски убирает её из словаря
# по сигналу destroyed, поэтому просроченные ключи не копятся.
_live: dict[tuple[str, str], InfoBar] = {}


def _resolve_parent(parent: QWidget | None) -> QWidget | None:
    """Окно, к которому относится всплывашка.

    ``widget.window()`` вместо верхнего края экрана: иначе вспышка из
    CashSCP встаёт над главным окном, а это разные окна приложения.
    """
    if parent is None:
        return None
    return parent.window()


def _show(
    message: str,
    level: Level,
    title: str,
    parent: QWidget | None,
) -> None:
    host = _resolve_parent(parent)
    if host is None:
        # Без окна показать нечего; запись в журнале уже сделана.
        return

    key = (message, str(level))
    count = _coalescer.bump(message, level)

    existing = _live.get(key)
    if existing is not None:
        existing.contentLabel.setText(f"{message}  ×{count}")
        return

    bar = InfoBar.new(
        _ICONS[level],
        title,
        f"{message}  ×{count}" if count > 1 else message,
        isClosable=True,
        duration=DURATION_MS[level],
        position=TOAST_POSITION,
        parent=host,
    )
    bar.destroyed.connect(lambda *_, k=key: _live.pop(k, None))
    _live[key] = bar


def notify(
    message: str,
    level: str | Level = Level.INFO,
    *,
    title: str = "",
    parent: QWidget | None = None,
) -> None:
    """Сообщить пользователю: записать в журнал и показать всплывашку."""
    resolved = normalize_level(level)
    get_notification_manager().record(message, resolved, title=title)
    _show(message, resolved, title, parent)


def confirm(
    title: str,
    text: str,
    *,
    parent: QWidget | None = None,
    destructive: bool = False,
    yes_text: str | None = None,
) -> bool:
    """Спросить подтверждение. Остаётся модальным, в журнал не пишет.

    Вызывать только из обработчика Qt-слота: ``exec()`` внутри
    asyncio-колбэка роняет вложенный Qt-цикл.

    ``destructive`` задаёт надпись по умолчанию: «Удалить» вместо
    «Выполнить». Места, где надпись своя — «Перезагрузить», «Очистить»,
    «Сбросить» — передают ``yes_text``: иначе кнопка удаления обещает
    действие, которого в этом окне нет.
    """
    host = _resolve_parent(parent)
    if host is None:
        return False
    dialog = MessageBox(title, text, host)
    dialog.yesButton.setText(yes_text or ("Удалить" if destructive else "Выполнить"))
    dialog.cancelButton.setText("Отмена")
    return bool(dialog.exec())
```

Удаление `setFont` и импорта `theme_helper` из этого шага убрано: кегль
текста InfoBar задаёт сам qfluentwidgets, трогать его не нужно.

- [ ] **Шаг 4: Проверить юнит-тесты склейки**

Запустить `.venv\Scripts\python.exe -m pytest tests\test_feedback.py -q -p no:cacheprovider`.

Ожидание: `10 passed`.

- [ ] **Шаг 5: Написать тесты виджета**

Создать `tests/test_feedback_widgets.py`:

```python
"""Всплывашка: липкая ошибка, склейка, запись в журнал."""

from __future__ import annotations

import pytest

pytest.importorskip("PySide6")

from cashcontrol.gui import feedback
from cashcontrol.gui.notification_manager import Level


class _FakeSignal:
    def __init__(self) -> None:
        self.slots: list = []

    def connect(self, fn) -> None:
        self.slots.append(fn)


class _FakeLabel:
    def __init__(self) -> None:
        self.text = ""

    def setText(self, value: str) -> None:
        self.text = value


class _FakeBar:
    def __init__(self) -> None:
        self.destroyed = _FakeSignal()
        self.contentLabel = _FakeLabel()


def test_error_never_hides_itself():
    """Отрицательная длительность отключает автоскрытие в qfluentwidgets."""
    assert feedback.DURATION_MS[Level.ERROR] < 0


def test_transient_levels_hide_themselves():
    for level in (Level.INFO, Level.SUCCESS, Level.WARNING):
        assert feedback.DURATION_MS[level] > 0


def test_warning_outlives_info():
    """Предупреждение держится дольше обычного сообщения."""
    assert feedback.DURATION_MS[Level.WARNING] > feedback.DURATION_MS[Level.INFO]


def test_notify_writes_journal_and_shows(monkeypatch):
    """notify пишет в тот же журнал, что читает панель, — в синглтон."""
    from cashcontrol.gui.notification_manager import get_notification_manager

    shown: list[tuple[str, Level]] = []
    monkeypatch.setattr(
        feedback, "_show", lambda m, l, t, p: shown.append((m, l))
    )
    manager = get_notification_manager()
    manager.clear()

    feedback.notify("сбор завершён", Level.SUCCESS, title="Сбор данных")

    assert shown == [("сбор завершён", Level.SUCCESS)]
    assert manager.get_all()[0].message == "сбор завершён"


def test_typo_in_level_reaches_journal_as_info(monkeypatch):
    from cashcontrol.gui.notification_manager import get_notification_manager

    shown: list[Level] = []
    monkeypatch.setattr(feedback, "_show", lambda m, l, t, p: shown.append(l))
    manager = get_notification_manager()
    manager.clear()

    feedback.notify("опечатка в уровне", "sucess")

    assert shown == [Level.INFO]
    assert manager.get_all()[0].level is Level.INFO


def test_repeats_merge_into_one_bar(monkeypatch):
    """Три одинаковых сообщения — одна полоса со счётчиком ×3."""
    created: list[_FakeBar] = []

    monkeypatch.setattr(feedback, "_resolve_parent", lambda p: object())
    monkeypatch.setattr(feedback, "_live", {})
    monkeypatch.setattr(feedback, "_coalescer", feedback.Coalescer())
    monkeypatch.setattr(
        feedback.InfoBar, "new", staticmethod(lambda *a, **k: created.append(_FakeBar()) or created[-1])
    )

    for _ in range(3):
        feedback._show("перезагрузка", Level.ERROR, "Ошибка", None)

    assert len(created) == 1
    assert created[0].contentLabel.text.endswith("×3")


def test_different_messages_get_their_own_bars(monkeypatch):
    created: list[_FakeBar] = []

    monkeypatch.setattr(feedback, "_resolve_parent", lambda p: object())
    monkeypatch.setattr(feedback, "_live", {})
    monkeypatch.setattr(feedback, "_coalescer", feedback.Coalescer())
    monkeypatch.setattr(
        feedback.InfoBar, "new", staticmethod(lambda *a, **k: created.append(_FakeBar()) or created[-1])
    )

    feedback._show("одно", Level.ERROR, "", None)
    feedback._show("другое", Level.ERROR, "", None)

    assert len(created) == 2


def test_no_parent_means_no_bar_but_journal_already_has_it(monkeypatch):
    created: list[_FakeBar] = []
    monkeypatch.setattr(feedback, "_resolve_parent", lambda p: None)
    monkeypatch.setattr(
        feedback.InfoBar, "new", staticmethod(lambda *a, **k: created.append(_FakeBar()))
    )

    feedback._show("без окна", Level.INFO, "", None)

    assert created == []
```

- [ ] **Шаг 6: Прогнать тесты виджета**

Запустить `.venv\Scripts\python.exe -m pytest tests\test_feedback_widgets.py -q -p no:cacheprovider`.

Ожидание: `8 passed`.

- [ ] **Шаг 7: Общий прогон**

Ожидание: `pytest` зелёный, `ruff check src tests` чистый.

---

### Задача 3: Сторожевые тесты и мёртвые `TOP_SCREEN`

**Файлы:**
- Создать: `tests/test_feedback_guards.py`
- Изменить: `src/cashcontrol/gui/tab_manager.py:202`, `src/cashcontrol/gui/tab_manager.py:286`

**Интерфейсы:**
- Потребляет: `feedback.notify`, `feedback.confirm`.
- Производит: запрет на возврат старых путей.

- [ ] **Шаг 1: Написать сторожевые тесты**

Создать `tests/test_feedback_guards.py`:

```python
"""Запрет на возврат к разрозненным способам обратной связи.

Каждый тест ловит конкретный способ, которым проект возвращался к
старым путям: несуществующее значение enum, литералы времени жизни,
прямые вызовы InfoBar и QMessageBox мимо единого API.
"""

from __future__ import annotations

import re
from pathlib import Path

import pytest

SRC = Path(__file__).resolve().parent.parent / "src" / "cashcontrol"
# Единственный файл, которому положено знать про Qt-обратную связь.
ALLOWED = {"feedback.py"}
# Девять мест, где нужен ответ пользователя: они остаются модальными.
DECISION_CALLS = 9


def _py_files() -> list[Path]:
    return [p for p in SRC.rglob("*.py") if p.name not in ALLOWED]


def test_top_screen_does_not_exist_in_qfluentwidgets():
    """Причина 12 мёртвых мест: enum не содержит этого значения."""
    from qfluentwidgets import InfoBarPosition

    assert not hasattr(InfoBarPosition, "TOP_SCREEN")


def test_no_top_screen_in_code():
    """Значения нет в enum — обращение к нему всегда падает.

    Проверка идёт по `_py_files()`, то есть уважает `PENDING`: пока
    `toolbar.py` не мигрирован, там есть настоящий код с этим значением,
    и его убирает задача 4. Строки-комментарии пропускаются, чтобы
    описание самого бага не попадало в отчёт.
    """
    offenders = [
        f"{_rel(p)}:{i}"
        for p in _py_files()
        for i, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1)
        if "TOP_SCREEN" in line and not line.lstrip().startswith("#")
    ]
    assert not offenders, f"TOP_SCREEN не существует в enum: {offenders}"


def test_no_duration_literals_outside_feedback():
    pattern = re.compile(r"duration\s*=\s*\d+")
    offenders = [
        f"{p.relative_to(SRC)}: {line.strip()}"
        for p in _py_files()
        for line in p.read_text(encoding="utf-8").splitlines()
        if pattern.search(line)
    ]
    assert not offenders, f"время жизни задаётся только уровнем: {offenders}"


def test_no_direct_infobar_or_qmessagebox():
    pattern = re.compile(r"\bInfoBar\.(success|error|warning|info)\(|\bQMessageBox\.(information|warning|critical|question)\(")
    offenders = [
        str(p.relative_to(SRC)) for p in _py_files()
        if pattern.search(p.read_text(encoding="utf-8"))
    ]
    assert not offenders, f"только через feedback.notify: {offenders}"


def test_no_private_toast_helper():
    offenders = [
        str(p.relative_to(SRC))
        for p in _py_files()
        if re.search(r"(?<![A-Za-z])_toast\(", p.read_text(encoding="utf-8"))
    ]
    assert not offenders, f"свой обход InfoBar больше не нужен: {offenders}"


def test_no_direct_manager_notify():
    offenders = [
        str(p.relative_to(SRC))
        for p in _py_files()
        if "get_notification_manager().notify(" in p.read_text(encoding="utf-8")
    ]
    assert not offenders, f"запись и показ делает feedback.notify: {offenders}"
```

- [ ] **Шаг 2: Убедиться, что тесты падают**

Запустить `.venv\Scripts\python.exe -m pytest tests\test_feedback_guards.py -q -p no:cacheprovider`.

Ожидание: падают `test_no_top_screen_in_code`, `test_no_duration_literals_outside_feedback`, `test_no_direct_infobar_or_qmessagebox`.

- [ ] **Шаг 3: Починить два оставшихся места с `TOP_SCREEN` в `tab_manager.py`**

Первое, `tab_manager.py:199-202`:

```python
        if self._session_mgr.session_count() >= max_tabs:
            mw = self.window()
            if type(mw).__name__ != "MainWindow":
                mw = None
            feedback.notify(
                f"Максимальное количество вкладок: {max_tabs}",
                Level.WARNING,
                title="Лимит вкладок",
                parent=mw or self,
            )
            return None
```

Второе, `tab_manager.py:284-286`:

```python
        if self._session_mgr.has_session(new_ip):
            mw = self.window()
            if type(mw).__name__ != "MainWindow":
                mw = None
            feedback.notify(
                f"Вкладка для {new_ip} уже существует",
                Level.WARNING,
                title="Вкладка уже открыта",
                parent=mw or self,
            )
            return
```

Добавить импорты `from cashcontrol.gui import feedback` и
`from cashcontrol.gui.notification_manager import Level`.
Убрать `InfoBar` и `InfoBarPosition` из импортов `qfluentwidgets`, если
после этих правок в файле не осталось других их употреблений — проверить
по всему файлу, а не только по этим двум местам.

- [ ] **Шаг 4: Временно ослабить остальные сторожевые тесты**

Они проверяют ещё не мигрированные файлы. Добавить в `tests/test_feedback_guards.py` список файлов, миграция которых ещё не выполнена, и исключать их до соответствующих задач:
```python
# Файлы, ещё не переведённые на feedback. По мере выполнения задач 4-9
# имена удаляются из списка; последним убирается сам список.
#
# Ключ — путь относительно src/cashcontrol через прямой слэш. Сравнивать
# только имя файла нельзя: session.py встречается трижды, main_window.py
# и settings_dialog.py — дважды, и ослабление накрыло бы лишние файлы.
PENDING = {
    "gui/toolbar.py",
    "gui/cash_session_widget.py",
    "gui/widgets/virtual_keyboard.py",
    "gui/widgets/info_section_widget.py",
    "gui/status_bar.py",
    "gui/dialogs/command_editor.py",
    "gui/dialogs/settings/settings_dialog.py",
    "gui/dialogs/settings/tab_logs.py",
    "gui/dialogs/settings/tab_connection.py",
    "gui/dialogs/setup_wizard/wizard.py",
    "builtin/file_manager/gui/session.py",
    "builtin/file_manager/gui/window.py",
    "builtin/terminal/ui/main_window.py",
    "builtin/db_viewer/storage.py",
    "builtin/db_viewer/data_panel.py",
    "builtin/db_viewer/sql_console.py",
    "builtin/db_viewer/widget.py",
    "builtin/db_viewer/tables_panel.py",
}


def _rel(path: Path) -> str:
    return path.relative_to(SRC).as_posix()


def _py_files() -> list[Path]:
    return [
        p
        for p in SRC.rglob("*.py")
        if _rel(p) != "gui/feedback.py" and _rel(p) not in PENDING
    ]
```

Здесь `ALLOWED` из шага 1 заменён точным путём `gui/feedback.py`:
сравнение по имени задевало бы одноимённый файл, если бы он появился.

и в `_py_files()` вернуть файлы, чей относительный путь не входит в `PENDING`:

```python
def _py_files() -> list[Path]:
    return [
        p for p in SRC.rglob("*.py")
        if _rel(p) != "gui/feedback.py" and _rel(p) not in PENDING
    ]
```

Тест `test_no_top_screen_in_code` ослабления не получает: его задача 3
закрывает полностью.

- [ ] **Шаг 5: Проверить**

Запустить `.venv\Scripts\python.exe -m pytest tests\test_feedback_guards.py -q -p no:cacheprovider`.

Ожидание: `6 passed`. Итог по новым файлам: `test_feedback.py` — 10, `test_feedback_widgets.py` — 8, `test_feedback_guards.py` — 6.

---

### Задача 4: `toolbar.py` — 32 места

**Файлы:**
- Изменить: `src/cashcontrol/gui/toolbar.py`
- Тест: `tests/test_feedback_guards.py` (убрать `toolbar.py` из `PENDING`)

**Интерфейсы:**
- Потребляет: `feedback.notify`, `feedback.confirm`.
- Производит: удалённый `_show_info`.

Самый крупный файл: треть всех мест вызова. Ключевое в нём — сообщение
«Нет активной вкладки», которое сейчас идёт и через `_show_info`
(невидимо), и через `notify` (в журнале) в зависимости от кнопки.

- [ ] **Шаг 1: Удалить `_show_info`**

Удалить метод `toolbar.py:310-318` целиком вместе с `level_map` и
`InfoBarPosition.TOP_SCREEN`. Все десять его вызовов заменяются на
`feedback.notify` по таблице ниже.

- [ ] **Шаг 2: Заменить вызовы по таблице**

| Строка | Было | Стало | Уровень |
|---|---|---|---|
| 297 | `_show_info("Нет активной вкладки", ...)` | `notify("Нет активной вкладки: откройте вкладку с кассой", Level.WARNING, parent=self)` | warning |
| 337 | `MessageBox("Перезагрузка кассы", ...)` + `dlg.yesButton.setText("Перезагрузить")` + `if dlg.exec()` | `if not confirm("Перезагрузка кассы", f"Перезагрузить кассу {ip}?", parent=self, yes_text="Перезагрузить"): return` | решение |
| 349, 399, 681 | `notify(..., level="warning")` | `notify(..., Level.WARNING, parent=self)` | warning |
| 353, 361, 380, 390, 393 | `notify(..., level=...)` | `notify(..., Level.<уровень>, parent=self)` | по смыслу |
| 415, 512, 737 | `_show_info(...)` | как строка 297 | warning |
| 494, 499, 600, 608, 687, 706, 721 | `notify(...)` | `notify(..., Level.INFO, parent=self)` | info |
| 527 | `MessageBox("Нет пароля", ...).exec()` | `notify(f"Не удалось получить пароль для {ip}. Проверьте настройки подключения.", Level.ERROR, title="Нет пароля", parent=self)` | error |
| 590 | `_show_info("Сбор данных", ...)` | `notify("Откройте вкладку с подключённой кассой", Level.WARNING, title="Сбор данных", parent=self)` | warning |
| 698 | `notify(f"Ошибка загрузки DB Viewer: {e}", level="error")` | `notify(f"Ошибка загрузки DB Viewer: {e}", Level.ERROR, parent=self)` | error |
| 779 | `MessageBox("Подтверждение", ...)` + `yesButton.setText("Выполнить")` | `confirm(title, text, parent=self)` | решение |
| 848 | `MessageBox("Ошибка", "Касса не подключена", ...).exec()` | `notify("Касса не подключена", Level.ERROR, title="Ошибка", parent=self)` | error |
| 878 | `MessageBox("Ошибка команды", result.message, ...).exec()` | `notify(result.message, Level.ERROR, title="Ошибка команды", parent=self)` | error |
| 882 | `MessageBox("Ошибка", f"Неожиданная ошибка: {e}", ...).exec()` | `notify(f"Неожиданная ошибка: {e}", Level.ERROR, title="Ошибка", parent=self)` | error |
| 912 | `_show_info("Шаблон клавиатуры", ...)` | `notify(text, Level.WARNING, title="Шаблон клавиатуры", parent=self)` | warning |
| 930, 934 | `_show_info("Клавиатура", ..., level="error")` | `notify(..., Level.ERROR, title="Клавиатура", parent=self)` | error |
| 943 | `_show_info("Клавиатура", f"Сессия {ip}: session=None", level="warning")` | `notify(f"У кассы {ip} нет активного подключения", Level.ERROR, title="Клавиатура", parent=self)` | error |
| 964 | `_show_info("Клавиатура", f"Ошибка: {e}", level="error")` | `notify(f"Ошибка: {e}", Level.ERROR, title="Клавиатура", parent=self)` | error |

Строку 943 переписывается и текст: «session=None» — внутреннее имя
переменной, пользователю оно ничего не говорит.

- [ ] **Шаг 3: Привести импорты**

Заменить `get_notification_manager` из `notification_manager` на
`feedback.notify` и `Level`. Убрать `InfoBar`, `InfoBarPosition` из
импортов `qfluentwidgets`, если они больше не используются в файле.

Оставить `self._add_history(...)` как есть: «История» пишет действия,
уведомление — подтверждение. Оба канала нужны, это не дублирование,
а разные вопросы.

- [ ] **Шаг 4: Снять `toolbar.py` с ослабления**

Убрать `"toolbar.py"` из `PENDING` в `tests/test_feedback_guards.py`.

- [ ] **Шаг 5: Проверить**

Запустить полный `pytest` и `ruff check src tests`. Ожидание: зелено.

---

### Задача 5: db_viewer — 21 место в 5 файлах

**Файлы:**
- Изменить: `src/cashcontrol/builtin/db_viewer/storage.py`, `data_panel.py`, `sql_console.py`, `widget.py`, `tables_panel.py`
- Тест: `tests/test_feedback_guards.py`

**Интерфейсы:**
- Потребляет: `feedback.notify`, `feedback.confirm`.
- Производит: удалённую `_toast`.

- [ ] **Шаг 1: Удалить `_toast`**

Удалить `storage.py:53-57`. Она — второй собственный обход InfoBar со
своей позицией `TOP_RIGHT` и своим `duration=4000`.

- [ ] **Шаг 2: Заменить вызовы**

Каждый `_toast(widget, kind, text)` заменяется на
`notify(text, Level.<KIND.upper()>, parent=widget)`.

`kind` уже принимает `success`, `error`, `warning`, `info` — значения
совпадают с `Level`, нужен только `upper()`.

В `data_panel.py:365` вместо `QMessageBox.question(...)` поставить:

```python
        if not feedback.confirm(
            "Удаление",
            f"Удалить выбранную запись? Действие необратимо.",
            parent=self,
            destructive=True,
        ):
            return
```

- [ ] **Шаг 3: Снять ослабление**

Убрать из `PENDING`: `data_panel.py`, `sql_console.py`, `widget.py`,
`tables_panel.py`, `storage.py`.

- [ ] **Шаг 4: Проверить**

Полный `pytest` и `ruff`. Ожидание: зелено.

---

### Задача 6: CashSCP — 9 мест

**Файлы:**
- Изменить: `src/cashcontrol/builtin/file_manager/gui/session.py`, `window.py`
- Тест: `tests/test_feedback_guards.py`

**Интерфейсы:**
- Потребляет: `feedback.notify`, `feedback.confirm`.
- Производит: ничего нового.

Здесь `parent` — `self._host`, окно CashSCP: привязка к своему окну
здесь важнее всего, вспышка иначе встала бы над главным окном.

- [ ] **Шаг 1: Заменить восемь информационных окон в `session.py`**

| Строка | Текст | Уровень |
|---|---|---|
| 359, 376 | сообщение об ошибке из `message` | `Level.ERROR` |
| 410 | `message` в заголовке «CashSCP» | `Level.ERROR` |
| 453 | «Ничего не выбрано» | `Level.WARNING` |
| 457 | «Нет подключения» (копирование) | `Level.WARNING` |
| 526 | «Выберите один элемент» (переименование) | `Level.WARNING` |
| 585 | «Выберите один файл» (редактор) | `Level.WARNING` |
| 612 | «Нет подключения» (редактор) | `Level.WARNING` |

Формат: `feedback.notify("Ничего не выбрано", Level.WARNING, title="Копирование", parent=self._host)`.

Заголовок берётся из второго аргумента `QMessageBox` — так «Копирование»
и «Редактор» не теряются.

- [ ] **Шаг 2: Оставить статус-строку CashSCP как есть**

`window.py:338-342` содержит `_status`, который зовёт `self.statusBar()
.showMessage(text)`. Это не обратная связь, а строка состояния: CashSCP
собственное окно `QMainWindow` со своим статус-баром, и раньше там был
именно `showMessage`. Мой прежний довод, что «в приложении своя панель,
значит статус-бара Qt нет», к этому окну не относится: панель приложения
живёт в главном окне, а у CashSCP свой статус-бар.

Здесь важно не расширить замену: `_status` вызывается один раз, при
открытии окна, со строкой «Готово». Если перенаправить его на `notify`,
то при каждом открытии CashSCP всплывала бы полоса, а в журнал панели
сыпались бы записи о ничего не значащем событии.

Трогать нечего, кроме того, чтобы снять `showMessage` из запретов
сторожевых тестов. Обоснование: статус-строка верхнеуровневого окна — не
дублирование обратной связи, а его собственный элемент управления.
Запрет касается всплывашек и модальных окон, а не строк состояния.

- [ ] **Шаг 3: Снять ослабление**

Убрать из `PENDING`: `session.py`, `window.py`.

- [ ] **Шаг 4: Проверить**

Полный `pytest` и `ruff`. Ожидание: зелено.

---

### Задача 7: Диалоги и настройки — 14 мест

**Файлы:**
- Изменить: `src/cashcontrol/gui/dialogs/command_editor.py`, `settings_dialog.py`, `tab_logs.py`, `tab_connection.py`, `setup_wizard/wizard.py`
- Тест: `tests/test_feedback_guards.py`

**Интерфейсы:**
- Потребляет: `feedback.notify`, `feedback.confirm`.
- Производит: русская кнопка «Отмена» вместо `Cancel` во всех девяти решениях.

- [ ] **Шаг 1: Решения перевести на `confirm`**

| Строка | Место | `destructive` |
|---|---|---|
| `command_editor.py:534` | удалить команду | да |
| `tab_logs.py:130` | удалить логи | да |
| `tab_connection.py:247` | очистить SSH-пароли | да |
| `tab_connection.py:261` | очистить пароли БД | да |

Остальные пять решений мигрированы в задачах 4, 5 и 9
(`toolbar.py` — два, `db_viewer` — одно, `status_bar` — одно,
`info_section_widget` — одно).

- [ ] **Шаг 2: Информационные окна перевести на `notify`**

| Файл | Строки | Уровень |
|---|---|---|
| `command_editor.py` | 440, 474, 513, 542 | `Level.ERROR` |
| `settings_dialog.py` | 134 | `Level.ERROR` |
| `tab_logs.py` | 127 | `Level.WARNING` |
| `wizard.py` | 127 | `Level.WARNING` |

Кроме того, в пакете настроек остались три прямых `InfoBar.success` с
литералами `duration`, которых в таблице не было: `settings_dialog.py:148`
(сохранено, 2000 мс), `settings_dialog.py:156` (применено, 2000 мс) и
`tab_logs.py:159` (удаление логов, 2500 мс). Их тоже перевести на
`feedback.notify` — иначе миграция пакета останется неполной, а
`settings_dialog.py` и `tab_logs.py` продолжат висеть в списке ослабления.

`parent` во всех — `self`.

- [ ] **Шаг 3: Снять ослабление**

Убрать из `PENDING`: `command_editor.py`, `settings_dialog.py`,
`tab_logs.py`, `tab_connection.py`, `wizard.py`.

- [ ] **Шаг 4: Проверить**

Полный `pytest` и `ruff`. Ожидание: зелено.

---

### Задача 8: Терминал, клавиатура, вкладки — 10 мест

**Файлы:**
- Изменить: `src/cashcontrol/builtin/terminal/ui/main_window.py`, `src/cashcontrol/gui/widgets/virtual_keyboard.py`, `src/cashcontrol/gui/widgets/info_section_widget.py`, `src/cashcontrol/gui/cash_session_widget.py`, `src/cashcontrol/gui/tab_manager.py`
- Изменить: `tests/test_tab_drop_upload.py`

**Интерфейсы:**
- Потребляет: `feedback.notify`, `feedback.confirm`.
- Производит: ничего нового.

- [ ] **Шаг 1: Терминал, два места**

`terminal/ui/main_window.py:394` и `:512` — информационные окна,
переводятся в `notify` с `parent=self`.

`_show_conn_failed` больше не нужен как обход: `notify` не блокирует,
значит и `QTimer.singleShot` в `_on_conn_failed` (`terminal/ui/main_window.py:390`)
можно убрать. Обойти `RuntimeError` на закрытом окне по-прежнему нужно —
`notify` на удалённом виджете тоже может бросить, поэтому оставить
`try/except RuntimeError` в новом коде.

- [ ] **Шаг 2: `virtual_keyboard.py`**

Строка 635 — ошибка сохранения раскладки, становится
`notify("Не удалось сохранить раскладку.", Level.ERROR, parent=self)`.
Единственный `notify` в файле (`get_notification_manager().notify`) —
перевести на `feedback.notify`.

- [ ] **Шаг 3: `info_section_widget.py`**

Строка 194 — решение со сбросом алиаса,
`confirm(..., yes_text="Сбросить")`.

- [ ] **Шаг 4: `cash_session_widget.py`**

Три вызова `notify` для выгрузки переносятся на `feedback.notify`.
Одновременно поправить `tests/test_tab_drop_upload.py`: тест подменяет
`nm.get_notification_manager` (строки 110-117 и 132-139), а после
перехода модуль импортирует `feedback.notify`. Заменить подмену на:

```python
    orig = feedback.notify
    feedback.notify = lambda message, level=Level.INFO, **kw: notices.append(
        (message, level)
    )
    try:
        widget.upload_dropped_files([str(f)])
    finally:
        feedback.notify = orig
```

и убрать `import cashcontrol.gui.notification_manager as nm`.

- [ ] **Шаг 5: Проверить**

Полный `pytest` и `ruff`. Особое внимание к
`tests/test_tab_drop_upload.py` — он проверяет, что при неудачной
выгрузке приходит уведомление.

`tab_manager.py` в эту задачу не входит: его два оставшихся места
`TOP_SCREEN` целиком закрывает задача 3, и после этого в файле не
остаётся сторожевых нарушений.

---

### Задача 9: Панель журнала в той же шкале

**Файлы:**
- Изменить: `src/cashcontrol/gui/status_bar.py`
- Тест: `tests/test_feedback.py`

**Интерфейсы:**
- Потребляет: `Level`, `font_size`, `color` из `theme_helper`.
- Производит: `_add_notif_item`, окрашенные по уровню.

- [ ] **Шаг 1: Написать падающий тест**

Дописать в `tests/test_feedback.py`:

```python
def test_notification_rows_are_tinted_by_level(qapp):
    """Строка журнала окрашена по уровню, как всплывашка."""
    from PySide6.QtGui import QColor

    from cashcontrol.gui.status_bar import CashStatusBar
    from cashcontrol.gui.notification_manager import Notification, get_notification_manager

    bar = CashStatusBar()
    bar.resize(600, 200)
    bar.add_notification(
        Notification(
            id=1,
            timestamp=__import__("datetime").datetime.now(),
            level=Level.ERROR,
            message="ошибка",
        )
    )
    item = bar._notif_list.item(0)
    assert item is not None
    assert item.foreground().color() != QColor(0, 0, 0)
    bar.deleteLater()
```

- [ ] **Шаг 2: Убедиться, что тест падает**

Запустить `.venv\Scripts\python.exe -m pytest tests\test_feedback.py::test_notification_rows_are_tinted_by_level -q -p no:cacheprovider`.

Ожидание: `AssertionError` — `_add_notif_item` не красит строки.

- [ ] **Шаг 3: Реализовать**

В `status_bar.py` изменить `_add_notif_item`, чтобы она принимала
уровень и красила строку, и добавить кегль из токенов:

```python
    def _add_notif_item(self, text: str, level: str) -> None:
        from cashcontrol.gui.theme_helper import color as _tc, font_size

        item = QListWidgetItem(text)
        item.setForeground(QColor(_tc(_tone_for(level))))
        item.setFont(self._notif_list.font())
        self._notif_list.insertItem(0, item)

    @staticmethod
    def _tone_for(level: str) -> str:
        """Тон текста строки журнала повторяет тон всплывашки."""
        return {
            "error": "error",
            "warning": "warning",
            "success": "success",
        }.get(str(level), "text_primary")
```

Вызов в `add_notification` привести к `self._add_notif_item(n.message, n.level)`.

Пустой `item.setFont(...)` из примера выше убрать — задача не про кегль,
а про цвет; кегль строк журнала приводится отдельно, если потребуется.

- [ ] **Шаг 4: Очистка журнала на `confirm`**

Строка 228 — девятое решение:

```python
        if not feedback.confirm(
            "Очистка",
            "Очистить все записи журнала?",
            parent=self.window(),
            yes_text="Очистить",
        ):
            return
```

- [ ] **Шаг 5: Проверить**

Полный `pytest` и `ruff`. Ожидание: зелено.

---

### Задача 10: Снять ослабления, убрать устаревший вход, приёмка

**Файлы:**
- Изменить: `tests/test_feedback_guards.py`, `src/cashcontrol/gui/notification_manager.py`
- Изменить: `docs/ARCHITECTURE.md`

**Интерфейсы:**
- Потребляет: всё из задач 1-9.
- Производит: закрытый набор правил.

- [ ] **Шаг 1: Убрать `PENDING`**

Удалить сам список `PENDING` из `tests/test_feedback_guards.py` и
вернуть `_py_files()` к исходному виду: исключать только `feedback.py`.

- [ ] **Шаг 2: Добавить проверку числа решений**

После миграции прямых `MessageBox` в проекте не остаётся вовсе: все
модальные окна идут через `feedback.confirm`. Поэтому сторож заменяется
на два: запрет прямых вызовов и проверку, что решений ровно девять.

Дописать в `tests/test_feedback_guards.py`:

```python
def test_no_direct_messagebox_anywhere():
    """После миграции модальные окна создаёт только feedback.confirm."""
    pattern = re.compile(r"(?<![A-Za-z])MessageBox\(|QMessageBox\.(question|information|warning|critical)\(")
    offenders = [
        f"{p.relative_to(SRC)}:{i}"
        for p in SRC.rglob("*.py")
        if p.name not in ALLOWED
        for i, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1)
        if pattern.search(line) and not line.lstrip().startswith("#")
    ]
    assert not offenders, f"модальные окна только через confirm: {offenders}"


def test_decision_count_is_nine():
    """Девять мест, где нужен ответ пользователя.

    Раньше модальных окон было 31, из них 9 с кнопкой выбора, а 22
    информационных. Информационные стали всплывашками; если появится
    десятое решение или потеряется одно из девяти — это регресс.

    Считаем разбором дерева, а не регуляркой: в `file_manager` есть
    `on_confirm` и вложенное `def confirm(paths, recursive)`, и
    регулярка по тексту считала бы их решениями, хотя это про
    перезапись по сети, а не про вопрос пользователю.
    """
    import ast

    total = 0
    where: list[str] = []
    for p in SRC.rglob("*.py"):
        if _rel(p) == "gui/feedback.py":
            continue
        tree = ast.parse(p.read_text(encoding="utf-8"))
        for node in ast.walk(tree):
            if not isinstance(node, ast.Call):
                continue
            if not isinstance(node.func, ast.Name) or node.func.id != "confirm":
                continue
            total += 1
            where.append(f"{_rel(p)}:{node.lineno}")
    assert total == DECISION_CALLS, f"ожидалось {DECISION_CALLS} решений, найдено {total}: {where}"
```

- [ ] **Шаг 3: Удалить `notify` из журнала**

Убрать метод `NotificationManager.notify` — все вызовы переведены на
`feedback.notify`, а сторожевой тест это проверяет.

- [ ] **Шаг 4: Обновить документацию**

В `docs/ARCHITECTURE.md` в разделе про уведомления указать: журнал
фиксирует всё, `feedback.notify` пишет и показывает, `feedback.confirm`
для решений, всплывашка одна позиция и одно время жизни на уровень.

- [ ] **Шаг 5: Приёмка глазами**

Запустить из исходников: `.venv\Scripts\python.exe -m cashcontrol.main`.

Проверить и отметить результат:
- всплывашка не перекрыта панелью вкладок в светлой и тёмной теме;
- если перекрыта — поменять `TOAST_POSITION` в `feedback.py` и перезапустить;
- ошибка остаётся на экране до закрытия, `info` уходит сама;
- серия одинаковых ошибок даёт одну полоску со счётчиком;
- панель внизу содержит каждое из этих сообщений;
- вспышка из CashSCP появляется в окне CashSCP, а не над главным;
- кнопка отмены во всех решениях называется «Отмена».

- [ ] **Шаг 6: Финальная проверка**

Запустить `.venv\Scripts\python.exe -m ruff check src tests`, затем
`.venv\Scripts\python.exe -m pytest -q -p no:cacheprovider`.

Ожидание: ruff чист, тестов не меньше, чем до начала работ
(603 на момент написания плана).

## Что осталось за рамками плана

Одиннадцать пользовательских действий, не дающих обратной связи вовсе,
не трогаются: это новое поведение, а не унификация. Перечень хранится
в `docs/backlog.md`. После этого плана API единый, и добавить
`notify` в эти места — одна строка на действие.

Возврат `status_requested` в CashSCP из бэклога — отдельная задача,
к этой не относится.
