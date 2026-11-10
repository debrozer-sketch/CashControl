"""Кэш маппинга USB-устройств: подхват правок и отсутствие файла.

Регрессия: кэш инвалидировался сравнением ``_mapping_path_used !=
mapping_file``, то есть только путей. Путь берётся из
``get_usb_mapping_file()`` и не меняется, поэтому условие никогда не
срабатывало: правки ``data/usb_id_mapping.json`` не подхватывались до
перезапуска процесса. Вторая половина: при отсутствующем файле условие
срабатывало на каждом вызове, и маппинг перечитывался и писал
предупреждение снова и снова.
"""

from __future__ import annotations

import json

import pytest

from cashcontrol.core.info.collectors import _usb_mapper


@pytest.fixture(autouse=True)
def _clean_cache():
    _usb_mapper.invalidate_cache()
    yield
    _usb_mapper.invalidate_cache()


@pytest.fixture
def mapping_file(tmp_path, monkeypatch):
    path = tmp_path / "usb_id_mapping.json"
    monkeypatch.setattr(_usb_mapper, "get_usb_mapping_file", lambda: path)
    return path


def _write(path, entries: dict) -> None:
    path.write_text(json.dumps(entries, ensure_ascii=False), encoding="utf-8")


_ENTRY_A = {
    "_schema": "v1",
    "Scanner A": {"usb_ids": ["05e0:1701"], "device_paths": ["/dev/usbSV05e0P1701"], "type": "scanner"},
}
_ENTRY_B = {
    "_schema": "v1",
    "Scale B": {"usb_ids": ["0403:6001"], "device_paths": ["/dev/ttyS3"], "type": "scale"},
}


def test_loads_file_and_filters_by_type(mapping_file):
    _write(mapping_file, _ENTRY_A)
    assert set(_usb_mapper.load_usb_mapping()) == {"Scanner A"}
    assert set(_usb_mapper.load_usb_mapping("scanner")) == {"Scanner A"}
    assert _usb_mapper.load_usb_mapping("scale") == {}


def test_schema_key_is_never_returned(mapping_file):
    _write(mapping_file, _ENTRY_A)
    assert "_schema" not in _usb_mapper.load_usb_mapping()


def test_edited_mapping_is_picked_up_without_restart(mapping_file):
    """Главный сценарий: правим файл, маппинг должен обновиться сам."""
    _write(mapping_file, _ENTRY_A)
    assert set(_usb_mapper.load_usb_mapping()) == {"Scanner A"}

    _write(mapping_file, _ENTRY_B)
    # Отпечаток включает mtime_ns и размер, но на быстрой ФС mtime_ns
    # всё равно различается — проверяем и сам результат.
    reloaded = _usb_mapper.load_usb_mapping()

    assert "Scanner A" not in reloaded, (
        "правка usb_id_mapping.json не подхватилась: сравнение только путей "
        "не срабатывает, нужен mtime"
    )
    assert set(reloaded) == {"Scale B"}


def test_rename_keeps_working_via_invalidate_cache(mapping_file):
    _write(mapping_file, _ENTRY_A)
    assert set(_usb_mapper.load_usb_mapping()) == {"Scanner A"}

    _usb_mapper.invalidate_cache()
    _write(mapping_file, _ENTRY_B)
    assert set(_usb_mapper.load_usb_mapping()) == {"Scale B"}


def test_missing_file_returns_empty_and_is_not_reread_every_call(mapping_file, caplog):
    """Нет файла: пустой результат и никаких повторных предупреждений."""
    with caplog.at_level("WARNING"):
        assert _usb_mapper.load_usb_mapping() == {}
        _usb_mapper.load_usb_mapping()
        _usb_mapper.load_usb_mapping("scanner")

    warnings = [r for r in caplog.records if "not found" in r.getMessage()]
    assert len(warnings) == 1, (
        f"файл читается заново на каждом вызове: {len(warnings)} предупреждений"
    )


def test_file_appearing_later_is_loaded(mapping_file):
    assert _usb_mapper.load_usb_mapping() == {}
    _write(mapping_file, _ENTRY_A)
    assert set(_usb_mapper.load_usb_mapping()) == {"Scanner A"}


def test_broken_json_does_not_poison_later_calls(mapping_file):
    mapping_file.write_text("{ не json", encoding="utf-8")
    assert _usb_mapper.load_usb_mapping() == {}

    _usb_mapper.invalidate_cache()
    _write(mapping_file, _ENTRY_A)
    assert set(_usb_mapper.load_usb_mapping()) == {"Scanner A"}


def test_lookup_by_device_path(mapping_file):
    _write(mapping_file, _ENTRY_A)
    mapping = _usb_mapper.load_usb_mapping("scanner")

    name, info = _usb_mapper.lookup_device_by_path("/dev/usbSV05e0P1701", mapping)
    assert name == "Scanner A"
    assert info is not None

    # Неизвестный последовательный порт получает читаемое имя COM.
    assert _usb_mapper.lookup_device_by_path("/dev/ttyS0", mapping)[0] == "COM1"
    assert _usb_mapper.lookup_device_by_path("/dev/ttyUSB0", mapping)[0] == "USB0"


def test_real_repo_mapping_file_is_readable():
    """Маппинг в рабочем дереве должен читаться без ошибок."""
    from cashcontrol.infrastructure.path_resolver import get_usb_mapping_file

    path = get_usb_mapping_file()
    assert path.is_file(), f"нет файла маппинга: {path}"

    mapping = _usb_mapper.load_usb_mapping()
    assert mapping, "маппинг пуст"
    assert _usb_mapper.load_usb_mapping("scanner"), "нет ни одного сканера"
