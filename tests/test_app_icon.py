"""Иконка приложения: постоянная заглушка в панели задач.

Старый баг: установленная программа иногда запускалась без иконки —
в панели задач висела системная заглушка, иногда с иконкой. Окно
зависело от двух внешних источников: чтения icon.ico с диска и поиска
панелью задач ярлыка с AppUserModelID. Теперь иконка вшита в
Qt-ресурсы, и источник один, встроенный.
"""

from __future__ import annotations

import pytest

pytest.importorskip("PySide6")


def test_icon_is_embedded_and_never_null(qapp):
    """Иконка достаётся из ресурса и содержит все размеры.

    Панель задач просит крупные размеры; ico без набора размеров дал бы
    растянутую мыльную картинку вместо чёткой иконки.
    """
    from cashcontrol.gui.app_icon import app_icon

    icon = app_icon()
    assert not icon.isNull(), "иконка не загрузилась ни из ресурса, ни из файла"
    sizes = {s.width() for s in icon.availableSizes()}
    assert {16, 32, 256} <= sizes, f"в иконке нет базовых размеров: {sizes}"


def test_app_icon_is_cached():
    """Кэш обязателен: каждый вызов QIcon с диска — лишнее чтение.

    Ресурс и так в памяти, но кэш единый для обоих источников: два окна,
    созданные в разных местах, обязаны делить один и тот же QIcon.
    """
    from cashcontrol.gui.app_icon import app_icon

    assert app_icon() is app_icon()


def test_resource_module_registers_schemas():
    """Модуль ресурса обязан регистрировать схему ':/' при импорте.

    Сторож против «исправил rc и забыл пересобрать»: пустой или
    нерегистрирующий модуль молча уводил бы иконку на файловый запасной
    путь, и intermittent-баг вернулся бы без единого следа в журнале.
    """
    from PySide6.QtCore import QFile

    from cashcontrol.gui.resources import resources_rc  # noqa: F401

    assert QFile.exists(":/icon.ico"), "ресурс :/icon.ico не зарегистрирован"
