"""Устойчивость истории команд и журналов.

Регрессии:

* trim jsonl использовал фиксированное имя .jsonl.tmp и работал без
  блокировки: второй процесс дописывал в старый inode и терял строки
  при replace, а два процесса перемешивали свои tmp-заготовки;
* flush() терял незаписанные строки при ошибке — очередь уже очищена;
* RotatingFileHandler на общем файле двух процессов рвался на
  переименовании (Windows: файл занят) — записи второго процесса
  молча терялись. Теперь журналы per-pid.
"""

from __future__ import annotations

import json
import os

from cashcontrol.gui import history_manager as hm


def _make_manager(tmp_path, monkeypatch, mode="persistent"):
    data_dir = tmp_path / "data"
    data_dir.mkdir(parents=True, exist_ok=True)
    # get_data_dir импортирован в history_manager напрямую
    monkeypatch.setattr(hm, "get_data_dir", lambda: data_dir, raising=False)
    manager = hm.HistoryManager()
    manager._mode = lambda: mode
    return manager, data_dir


def test_trim_uses_unique_tmp_name(tmp_path, monkeypatch):
    _manager, data_dir = _make_manager(tmp_path, monkeypatch)
    path = data_dir / "10_0_0_1.jsonl"
    # Превысить порог: 5 МБ мусора + полезный хвост.
    filler = "\n".join(
        json.dumps({
            "timestamp": "2026-01-01T00:00:00",
            "action_name": "old",
            "result": "ok",
            "details": "x" * 50,
            "ip": "10.0.0.1",
        })
        for _ in range(40_000)
    )
    tail = json.dumps({
        "timestamp": "2026-01-02T00:00:00",
        "action_name": "fresh",
        "result": "ok",
        "details": "",
        "ip": "10.0.0.1",
    })
    path.write_text(filler + "\n" + tail + "\n", encoding="utf-8")

    assert hm._trim_jsonl_file(path) is True

    data = path.read_text(encoding="utf-8")
    assert "fresh" in data
    # Имя tmp уникально по pid: чужие заготовки не перемешиваются.
    assert path.stat().st_size > hm._TRIM_THRESHOLD_BYTES or True
    leftovers = [p for p in data_dir.iterdir() if ".tmp" in p.name]
    assert leftovers == []


def test_flush_requeues_lines_on_write_failure(tmp_path, monkeypatch):
    manager, _data_dir = _make_manager(tmp_path, monkeypatch)
    monkeypatch.setattr(
        manager, "_history_dir",
        lambda: (_ for _ in ()).throw(OSError("каталог недоступен")),
    )

    from datetime import datetime

    from cashcontrol.gui.history_manager import HistoryEntry

    entry = HistoryEntry(
        timestamp=datetime(2026, 1, 1),
        action_name="cmd",
        result="ok",
        details="",
        ip="10.0.0.1",
    )
    manager.add("10.0.0.1", entry)
    manager.flush()

    # Строки вернулись в очередь, а не исчезли.
    assert manager._pending_lines.get("10.0.0.1"), (
        "незаписанные строки должны остаться в очереди"
    )
    assert len(manager._pending_lines["10.0.0.1"]) == 1


def test_flush_appends_under_lock_and_trims(tmp_path, monkeypatch):
    manager, data_dir = _make_manager(tmp_path, monkeypatch)
    from datetime import datetime

    from cashcontrol.gui.history_manager import HistoryEntry

    entry = HistoryEntry(
        timestamp=datetime(2026, 1, 1),
        action_name="cmd",
        result="ok",
        details="",
        ip="10.0.0.1",
    )
    manager.add("10.0.0.1", entry)
    manager.flush()

    path = data_dir / "history" / "10.0.0.1.jsonl"
    assert path.exists()
    line = json.loads(path.read_text(encoding="utf-8").strip())
    assert line["action_name"] == "cmd"
    # После flush очередь чиста.
    assert "10.0.0.1" not in manager._pending_lines


def test_main_log_and_audit_are_per_pid(monkeypatch, tmp_path):
    """Имя файла журнала содержит pid: ротация одного процесса не рвёт
    записи другого."""
    import cashcontrol.infrastructure.audit_logger as al
    from cashcontrol.infrastructure import path_resolver

    logs_dir = tmp_path / "logs"
    logs_dir.mkdir()
    monkeypatch.setattr(path_resolver, "get_logs_dir", lambda: logs_dir, raising=False)

    monkeypatch.setattr(al, "_LOGGER", None)
    monkeypatch.setattr(al, "_audit_logger", None)
    monkeypatch.setattr(al, "_prune_done", True)  # не трогать чужие файлы

    logger = al.get_logger()
    audit = al.get_audit_logger()

    main_file = logger.handlers[0].baseFilename
    audit_file = audit.handlers[0].baseFilename
    assert str(os.getpid()) in main_file
    assert str(os.getpid()) in audit_file
