"""Атомарность и устойчивость пользовательских файлов.

Регрессии:

* sessions.json писался write_text — обрыв посреди записи оставлял
  обрезанный файл, вкладки после перезапуска пропадали;
* settings.json: при восстановлении после повреждения save() копировал
  текущий рабочий файл в .bak — если rename в .corrupt не удался,
  повреждение перезаписывало единственную хорошую копию;
* рабочая копия из .bak восстанавливалась через save(), который
  успевал затереть .bak до записи нового файла.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from cashcontrol.gui.session_manager import SessionManager


@pytest.fixture
def sessions_file(tmp_path, monkeypatch):
    from cashcontrol.infrastructure import path_resolver

    path = tmp_path / "sessions.json"
    monkeypatch.setattr(
        path_resolver, "get_sessions_file", lambda: path, raising=False
    )
    # session_manager импортирует get_sessions_file напрямую
    import cashcontrol.gui.session_manager as sm

    monkeypatch.setattr(sm, "get_sessions_file", lambda: path)
    return path


def test_save_sessions_creates_valid_file(sessions_file):
    manager = SessionManager()
    manager.save_sessions()
    assert sessions_file.exists()
    assert json.loads(sessions_file.read_text(encoding="utf-8")) == []


def test_save_sessions_replaces_existing(tmp_path, sessions_file):
    sessions_file.write_text('["10.0.0.1"]', encoding="utf-8")
    manager = SessionManager()
    manager.save_sessions()
    assert json.loads(sessions_file.read_text(encoding="utf-8")) == []


def test_save_sessions_atomic_no_tmp_left(sessions_file):
    """После записи в каталоге не остаётся tmp-файлов — replace прошёл."""
    manager = SessionManager()
    manager.save_sessions()
    leftovers = [p for p in sessions_file.parent.iterdir() if p.name.endswith(".tmp")]
    assert leftovers == []


def test_recover_restores_backup_without_destroying_it(tmp_path):
    """Рабочий файл повреждён и не переименовывается: .bak остаётся валидным."""
    import cashcontrol.infrastructure.config_manager as cm

    path = tmp_path / "settings.json"
    good = {"general": {"max_tabs": 7}, "connection": {}, "programs": {},
            "vnc_preview": {}, "builtin": {}}
    backup = path.with_suffix(".json.bak")
    backup.write_text(json.dumps(good), encoding="utf-8")

    manager = cm.ConfigManager.__new__(cm.ConfigManager)
    manager._initialized = True
    manager._path = path
    manager._last_good_text = None

    # rename не удаётся только для повреждённого файла (занят антивирусом):
    # атомарная запись восстановления проходит штатно
    real_replace = Path.replace

    def _selective_replace(self, target):
        if str(target).endswith(".json.corrupt"):
            raise OSError("файл занят")
        return real_replace(self, target)

    monkey_replace = pytest.MonkeyPatch()
    monkey_replace.setattr(Path, "replace", _selective_replace)
    try:
        path.write_text("{это не json", encoding="utf-8")
        settings = manager._load()
    finally:
        monkey_replace.undo()

    assert settings.general.max_tabs == 7
    # .bak не перезаписан повреждением
    assert json.loads(backup.read_text(encoding="utf-8"))["general"]["max_tabs"] == 7
    # Рабочий файл восстановлен из копии
    assert json.loads(path.read_text(encoding="utf-8"))["general"]["max_tabs"] == 7


def test_save_uses_cached_good_text_for_backup(tmp_path):
    """save() пишет .bak из памяти: повреждённый рабочий файл не утекает в копию."""
    import cashcontrol.infrastructure.config_manager as cm

    path = tmp_path / "settings.json"
    path.write_text("{это не json", encoding="utf-8")

    manager = cm.ConfigManager.__new__(cm.ConfigManager)
    manager._initialized = True
    manager._path = path
    manager._last_good_text = '{"general": {"max_tabs": 3}}'
    manager._settings = cm.Settings()

    manager.save()

    backup = path.with_suffix(".json.bak")
    # В .bak — последняя хорошая версия, а не повреждённый рабочий файл.
    assert json.loads(backup.read_text(encoding="utf-8")) == {"general": {"max_tabs": 3}}
    # Рабочий файл теперь валиден.
    json.loads(path.read_text(encoding="utf-8"))
