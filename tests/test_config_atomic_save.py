"""CC-07 + CC-14: атомарное сохранение и восстановление настроек.

Было: save() писал settings.json напрямую через write_text — аварийное
завершение посреди записи оставляло обрезанный файл; _load при ошибке
разбора молча брал дефолты, уничтожая доступ к прежней конфигурации.
"""

from __future__ import annotations

import json

import pytest

from cashcontrol.infrastructure import config_manager
from cashcontrol.infrastructure.config_manager import ConfigManager, Settings
from cashcontrol.infrastructure.dc_models import to_dict


@pytest.fixture
def cfg(tmp_path, monkeypatch):
    """ConfigManager на файле во временном каталоге, не синглтон."""
    path = tmp_path / "settings.json"
    monkeypatch.setattr(
        ConfigManager, "_resolve_path", staticmethod(lambda: path)
    )
    monkeypatch.setattr(ConfigManager, "__new__", lambda cls: object.__new__(cls))

    def _init(self):
        self._initialized = True
        self._path = path
        self._last_good_text = None
        self._settings = self._load()

    monkeypatch.setattr(ConfigManager, "__init__", _init)
    yield path
    monkeypatch.undo()


def test_save_is_valid_json_and_loads_back(cfg):
    mgr = ConfigManager()
    mgr.settings.connection.ssh_port = 2222
    mgr.save()
    mgr2 = ConfigManager()
    assert mgr2.settings.connection.ssh_port == 2222


def test_save_leaves_original_intact_when_serialization_fails(cfg, monkeypatch):
    """Отказ сериализации не должен трогать рабочий файл."""
    mgr = ConfigManager()
    mgr.save()
    original = cfg.read_text(encoding="utf-8")

    def _broken(settings, **kw):
        raise RuntimeError("dump failed")

    monkeypatch.setattr(config_manager, "to_dict", _broken)
    with pytest.raises(RuntimeError):
        mgr.save()
    monkeypatch.undo()
    assert cfg.read_text(encoding="utf-8") == original, (
        "рабочий settings.json изменён при упавшей сериализации")
    assert not list(cfg.parent.glob("*.tmp")), "tmp-мусор остался"


def test_save_replaces_atomically_keeps_backup(cfg):
    mgr = ConfigManager()
    mgr.settings.connection.ssh_port = 2222
    mgr.save()  # первая запись: предыдущей версии ещё нет
    mgr.settings.connection.ssh_port = 3333
    mgr.save()
    bak = cfg.with_suffix(".json.bak")
    assert bak.exists(), "предыдущая рабочая версия не сохранена как .bak"
    data = json.loads(bak.read_text(encoding="utf-8"))
    assert data["connection"]["ssh_port"] == 2222, (
        "в .bak попала новая версия вместо предыдущей")
    assert json.loads(cfg.read_text(encoding="utf-8"))["connection"]["ssh_port"] == 3333


def test_corrupt_file_preserved_and_defaults_used(cfg, monkeypatch):
    """Повреждённый файл уходит в .corrupt, не стирается."""
    cfg.write_text("{broken json!!", encoding="utf-8")
    notified = []
    monkeypatch.setattr(
        config_manager.ConfigManager, "_notify_recovery",
        lambda self, ok: notified.append(ok),
    )
    mgr = ConfigManager()
    assert notified == [False]
    assert not cfg.exists()  # заменён дефолтами при первом save
    corrupt = cfg.with_suffix(".json.corrupt")
    assert corrupt.exists(), "повреждённый файл уничтожен вместо сохранения"
    assert mgr.settings.connection.ssh_port == 22


def test_recovery_from_valid_backup(cfg, monkeypatch):
    cfg.write_text("ГАРБАЖ", encoding="utf-8")
    bak = cfg.with_suffix(".json.bak")
    bak.write_text(
        json.dumps(
            to_dict(Settings(), mode="json", exclude_none=True),
            indent=2,
            ensure_ascii=False,
        ),
        encoding="utf-8",
    )
    # отличим восстановление от дефолтов: меняем поле в бэкапе
    data = json.loads(bak.read_text(encoding="utf-8"))
    data["connection"]["ssh_port"] = 2222
    bak.write_text(json.dumps(data), encoding="utf-8")

    notified = []
    monkeypatch.setattr(
        config_manager.ConfigManager, "_notify_recovery",
        lambda self, ok: notified.append(ok),
    )
    mgr = ConfigManager()
    assert notified == [True]
    assert mgr.settings.connection.ssh_port == 2222


def test_corrupt_backup_falls_back_to_defaults(cfg, monkeypatch):
    cfg.write_text("ГАРБАЖ", encoding="utf-8")
    cfg.with_suffix(".json.bak").write_text("тоже мусор", encoding="utf-8")
    notified = []
    monkeypatch.setattr(
        config_manager.ConfigManager, "_notify_recovery",
        lambda self, ok: notified.append(ok),
    )
    mgr = ConfigManager()
    assert notified == [False]
    assert mgr.settings.connection.ssh_port == 22


def test_no_recovery_loop_after_reset(cfg, monkeypatch):
    """После сброса на дефолты повторный запуск не зацикливает восстановление."""
    cfg.write_text("ГАРБАЖ", encoding="utf-8")
    monkeypatch.setattr(
        config_manager.ConfigManager, "_notify_recovery", lambda self, ok: None,
    )
    mgr = ConfigManager()
    mgr.save()  # первый запуск перезаписал рабочим файлом
    mgr2 = ConfigManager()
    assert mgr2.settings.connection.ssh_port == 22
    # .corrupt остался, но на загрузку больше не влияет
    assert cfg.with_suffix(".json.corrupt").exists()
