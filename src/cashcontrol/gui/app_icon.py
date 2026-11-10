"""App icon helpers shared by the main window and built-in software windows."""

from __future__ import annotations

from functools import lru_cache
from typing import TYPE_CHECKING

from PySide6.QtGui import QIcon

from cashcontrol.infrastructure.path_resolver import get_app_root

if TYPE_CHECKING:
    from pathlib import Path

    from PySide6.QtWidgets import QWidget

# Иконка вшита в Qt-ресурсы (resources_rc.py, собирается pyside6-rcc из
# resources.qrc). Файловый запасной путь оставлен для случаев, когда
# ресурс не зарегистрирован.
_QT_RESOURCE = ':/icon.ico'


@lru_cache(maxsize=1)
def app_icon_path() -> Path:
    root = get_app_root()
    for candidate in (
        root / "icon.ico",
        root / "src" / "cashcontrol" / "gui" / "resources" / "icon.ico",
    ):
        if candidate.is_file():
            return candidate
    return root / "icon.ico"


@lru_cache(maxsize=1)
def app_icon() -> QIcon:
    """Иконка приложения; сначала ресурс, затем файл.

    Вшитая иконка закрывает intermittent-баг пустой панели задач: раньше
    окно зависело от чтения icon.ico с диска и от того, найдёт ли панель
    задач ярлык с AppUserModelID. Зависание антивируса на файле или ярлык
    без AUMID (прямой запуск exe, обновление поверх) давали заглушку —
    причём не на каждой сессии, что делало баг нер reproducible.
    """
    try:
        from cashcontrol.gui.resources import resources_rc  # noqa: F401

        icon = QIcon(_QT_RESOURCE)
        if not icon.isNull():
            return icon
    except ImportError:
        pass
    return QIcon(str(app_icon_path()))


def apply_window_icon(window: QWidget) -> None:
    icon = app_icon()
    if not icon.isNull():
        window.setWindowIcon(icon)
