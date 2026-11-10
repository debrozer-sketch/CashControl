"""Подсказки горячих клавиш: при зажатом Ctrl под панелью инструментов
появляется строка-шпаргалка («S — SSH   W — WinSCP   D — БД …»).

Чипы поверх кнопок не прижились: буква на 32px кнопке либо мелкая,
либо перекрывает иконку, либо обрезается, а Shift-варианты пришлось
показывать текстом, который раздувал чип. Одна строка-легенда под
панелью решает всё разом: единый кегль, ничего не перекрывается,
влезают и Ctrl-сочетания, и F-клавиши.

Состояние ведётся по самим клавишам-модификаторам, а не по битам
event.modifiers(): у событий, переадресованных сфокусированному
виджету, биты бывают потеряны, и нулевые модификаторы ложно сбрасывали
подсветку. Alt-Tab с зажатым Ctrl ловится через applicationStateChanged,
иначе KeyRelease не придёт и подсказка зависнет.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from PySide6.QtCore import QEvent, QObject, QPoint, Qt, Signal
from PySide6.QtWidgets import QFrame, QHBoxLayout, QLabel, QWidget

if TYPE_CHECKING:
    from PySide6.QtWidgets import QApplication

# Полная шпаргалка: (клавиша, действие). Клавиша жирным, действие
# обычным — разбор строки не требует вглядываться в регистр.
LEGEND_ITEMS: list[tuple[str, str]] = [
    ("S", "SSH"),
    ("W", "WinSCP"),
    ("D", "БД"),
    ("R", "Рестарт"),
    ("Shift+R", "Ребут"),
    ("V", "VNC"),
    ("Shift+V", "Клиент"),
    ("T", "Вкладка"),
    ("F5", "Обновить"),
    ("F7", "Клавиатура"),
    ("F8", "Команды"),
]


class HotkeyHintLegend(QFrame):
    """Плавающая строка-шпаргалка под панелью инструментов."""

    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setObjectName("_hotkey_legend")
        self._label = None
        self._lay = QHBoxLayout(self)
        self._lay.setContentsMargins(12, 6, 12, 6)
        self._refresh_theme()
        self.hide()

    def _refresh_theme(self) -> None:
        """Перекраска при смене темы: цвета берутся из theme-токенов."""
        from cashcontrol.gui.theme_helper import color, font_size

        self.setStyleSheet(
            "QFrame#_hotkey_legend {"
            f"  background: {color('bg_tooltip')};"
            f"  border: 1px solid {color('border_primary')};"
            "  border-radius: 8px;"
            "}"
            "QFrame#_hotkey_legend QLabel {"
            "  background: transparent;"
            "  border: none;"
            f"  color: {color('text_primary')};"
            f"  font-size: {font_size('body')}px;"
            "}"
        )
        if self._label is None:
            parts = [
                f"<b>{key}</b>&nbsp;&ndash;&nbsp;{action}"
                for key, action in LEGEND_ITEMS
            ]
            self._label = QLabel("&nbsp;&nbsp;&nbsp;".join(parts), self)
            self._label.setTextFormat(Qt.TextFormat.RichText)
            self._lay.addWidget(self._label)

    def show_under(self, anchor: QWidget) -> None:
        """Показать строку под панелью anchor (в координатах окна-предка)."""
        self.adjustSize()
        parent = self.parentWidget()
        if parent is None:
            self.show()
            return
        top_left = anchor.mapTo(parent, QPoint(0, anchor.height()))
        x = max(8, top_left.x() + 8)
        avail = parent.width() - self.width() - 8
        if x > avail:
            x = max(8, avail)
        self.move(x, top_left.y() + 6)
        self.show()
        self.raise_()


class HotkeyHintController(QObject):
    """Фильтр событий приложения: следит за Ctrl (+Shift) и уведомляет."""

    hints_toggled = Signal(bool, bool)  # (видны, shift)

    def __init__(self, app: QApplication, parent: QObject | None = None) -> None:
        super().__init__(parent)
        self._ctrl = False
        self._shift = False
        app.installEventFilter(self)
        # Уход из приложения с зажатым Ctrl (Alt-Tab, клик в чужое окно):
        # KeyRelease не придёт, и подсказка осталась бы навсегда.
        app.applicationStateChanged.connect(self._on_app_state)

    def eventFilter(self, obj, event) -> bool:
        etype = event.type()
        if etype in (QEvent.Type.KeyPress, QEvent.Type.KeyRelease):
            if event.isAutoRepeat():
                return False
            pressed = etype == QEvent.Type.KeyPress
            key = event.key()
            if key == Qt.Key.Key_Control:
                self._apply(pressed, self._shift)
            elif key == Qt.Key.Key_Shift:
                self._apply(self._ctrl, pressed)
        return False

    def _on_app_state(self, state) -> None:
        if state != Qt.ApplicationState.ApplicationActive:
            self._apply(False, False)

    def _apply(self, ctrl: bool, shift: bool) -> None:
        changed = ctrl != self._ctrl or (ctrl and shift != self._shift)
        self._ctrl, self._shift = ctrl, shift
        if changed:
            self.hints_toggled.emit(ctrl, shift)
