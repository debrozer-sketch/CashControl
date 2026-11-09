"""Подтверждение первого ключа хоста управляется из настроек.

Настройка ``ssh_confirm_first_key`` изначально правилась только руками в
settings.json: пользователь, которому окно подтверждения неудобно, не мог
найти выключатель. Галка живёт на вкладке подключений, рядом с SSH.
"""

from __future__ import annotations

import pytest

pytest.importorskip("PySide6")


def _conn():
    from cashcontrol.infrastructure.config_manager import ConfigManager

    return ConfigManager().settings.connection


def test_default_is_ask():
    """Без явной записи в конфиге доверие спрашивается."""
    assert _conn().ssh_confirm_first_key is True


def test_tab_loads_and_saves_the_toggle(qapp):
    from cashcontrol.gui.dialogs.settings.tab_connection import TabConnection
    from cashcontrol.infrastructure.config_manager import ConfigManager

    tab = TabConnection()
    cfg = ConfigManager()
    try:
        tab.load(cfg)
        assert tab.chk_confirm_key.isChecked() is True

        tab.chk_confirm_key.setChecked(False)
        tab.save(cfg)
        assert cfg.settings.connection.ssh_confirm_first_key is False

        tab.load(cfg)
        assert tab.chk_confirm_key.isChecked() is False
    finally:
        tab.deleteLater()
