"""Волна 6: отзывчивость GUI — тяжёлые синхронные участки в GUI-потоке.

Проверяется поведение, а не факт «вызова to_thread»: хвостовые чтения
должны возвращать корректные данные, диалог конфликта — возвращать
решение пользователя, заливка большой страницы — сохранять содержимое.
"""

from __future__ import annotations

import json
from datetime import datetime

import pytest

pytest.importorskip("PySide6")

from cashcontrol.builtin.db_viewer.data_grid import _DataGrid
from cashcontrol.gui.dialogs.logs_viewer import (
    _TRUNCATED_NOTE,
    _LogPanel,
)
from cashcontrol.gui.history_manager import (
    _HISTORY_TAIL_BYTES,
    HistoryEntry,
    HistoryManager,
    _read_jsonl_tail,
)

# ── GUI-01: ConflictPrompter ─────────────────────────────────────────────────

def _make_prompter(qapp, decision):
    from cashcontrol.builtin.file_manager.gui.runtime import ConflictPrompter

    p = ConflictPrompter()

    def _fake_ask(conflict):
        # имитация _ask: dialog.exec() в вложенном цикле, затем ответ
        p._reply.emit(decision)

    p._request.disconnect()
    p._request.connect(_fake_ask)
    return p


def _conflict():
    from cashcontrol.builtin.file_manager.service import ConflictInfo

    return ConflictInfo(source="a.txt", destination="b.txt")


def test_conflict_prompter_returns_dialog_decision(qapp):
    """Ответ диалога доходит до upload: раньше resolve падал с TypeError
    (asyncio.Event.wait(timeout) запрещён с 3.10) и передача рвалась
    сразу после ответа пользователя."""
    p = _make_prompter(qapp, ("overwrite", False))
    assert p.resolve(_conflict()) == ("overwrite", False)


def test_conflict_prompter_abort_raises(qapp):
    from cashcontrol.builtin.file_manager.models import OperationCancelledError

    p = _make_prompter(qapp, ("abort", False))
    with pytest.raises(OperationCancelledError):
        p.resolve(_conflict())


def test_conflict_prompter_apply_all_cached(qapp):
    p = _make_prompter(qapp, ("skip", True))
    assert p.resolve(_conflict()) == ("skip", True)
    # второй конфликт — из кеша, _ask больше не зовётся
    p._request.disconnect()
    assert p.resolve(_conflict()) == ("skip", True)
    p.reset()
    assert p.resolve(_conflict()) == ("skip", False)


# ── GUI-02: просмотрщик логов ────────────────────────────────────────────────

def _write_log(path, lines_count, line="x" * 100 + "\n"):
    with path.open("w", encoding="utf-8") as f:
        for i in range(lines_count):
            f.write(f"2026-11-07 10:00:{i % 60:02d} | DEBUG | mod:f{i} | {line}")


def test_logs_viewer_truncates_big_file(qapp, tmp_path, monkeypatch):
    from cashcontrol.gui.dialogs import logs_viewer as lv

    big = tmp_path / "app_20261107.log"
    _write_log(big, 30_000)  # ~3.7 МБ > _MAX_VIEW_BYTES
    monkeypatch.setattr(lv, "get_logs_dir", lambda: tmp_path)
    panel = lv._LogPanel("app_20261107.log")

    total_lines = 30_000
    # хвост читается, начало файла не тянулось в GUI-поток
    assert len(panel._all_lines) < total_lines
    assert panel._all_lines[0] == _TRUNCATED_NOTE
    plain = panel._text.toPlainText()
    assert "показан хвост" in plain


def test_logs_viewer_small_file_is_complete(qapp, tmp_path, monkeypatch):
    from cashcontrol.gui.dialogs import logs_viewer as lv

    small = tmp_path / "app_20261107.log"
    lines = [f"2026-11-07 10:00:{i % 60:02d} | INFO | mod | msg {i}" for i in range(50)]
    small.write_text("\n".join(lines) + "\n", encoding="utf-8")
    monkeypatch.setattr(lv, "get_logs_dir", lambda: tmp_path)
    panel = lv._LogPanel("app_20261107.log")
    assert panel._all_lines == lines
    assert _TRUNCATED_NOTE not in panel._text.toPlainText()


def test_logs_viewer_render_batched_blocks(qapp, tmp_path):

    from cashcontrol.gui.dialogs import logs_viewer as lv

    small = tmp_path / "app_20261107.log"
    lines = [
        f"2026-11-07 10:00:{i % 60:02d} | {'INFO' if i % 3 else 'ERROR'} | mod | msg {i}"
        for i in range(1500)
    ]
    small.write_text("\n".join(lines) + "\n", encoding="utf-8")

    panel = lv._LogPanel("app_20261107.log")
    panel._logs_dir = tmp_path
    panel._current_file = small
    panel.refresh()
    got = panel._text.toPlainText().splitlines()
    assert got == lines, "пачечная вставка обязана дать тот же документ"


def test_read_tail_window_skips_broken_first_line(tmp_path):
    f = tmp_path / "app.log"
    payload = ("q" * 300 + "\n") + ("ok\n" * 50)
    f.write_text(payload, encoding="utf-8")
    text, truncated = _LogPanel._read_tail(f, 100)
    assert truncated is True
    assert not text.startswith("q"), "оборванная строка должна срезаться"
    assert text.startswith("ok")


# ── GUI-03: история команд — чтение хвоста ───────────────────────────────────

def _entry(i: int) -> HistoryEntry:
    return HistoryEntry(
        timestamp=datetime(2026, 11, 7, 10, i // 60 % 60, i % 60),
        action_name=f"cmd_{i}",
        result="success",
        details="",
        ip="10.0.0.5",
    )


def test_read_jsonl_tail_returns_last_lines(tmp_path):
    f = tmp_path / "10.0.0.5.jsonl"
    records = [_entry(i).to_dict() for i in range(5000)]
    f.write_text(
        "".join(json.dumps(r, ensure_ascii=False) + "\n" for r in records),
        encoding="utf-8",
    )
    lines = _read_jsonl_tail(f, 100, _HISTORY_TAIL_BYTES)
    assert len(lines) >= 100
    parsed = [json.loads(line) for line in lines[-100:]]
    assert parsed[0]["action_name"] == "cmd_4900"
    assert parsed[-1]["action_name"] == "cmd_4999"


def test_history_manager_load_from_file_reads_tail(tmp_path, monkeypatch):
    hm = HistoryManager()
    monkeypatch.setattr(hm, "_history_dir", lambda: tmp_path)
    monkeypatch.setattr(hm, "_mode", lambda: "persistent")

    records = [_entry(i).to_dict() for i in range(3000)]
    (tmp_path / "10.0.0.5.jsonl").write_text(
        "".join(json.dumps(r, ensure_ascii=False) + "\n" for r in records),
        encoding="utf-8",
    )
    got = hm.get("10.0.0.5", limit=100)
    assert len(got) == 100
    assert got[0].action_name == "cmd_2999"  # обратный порядок: свежие первыми
    assert got[-1].action_name == "cmd_2900"


def test_history_manager_tail_skips_midline_cut(tmp_path, monkeypatch):
    hm = HistoryManager()
    monkeypatch.setattr(hm, "_history_dir", lambda: tmp_path)
    monkeypatch.setattr(hm, "_mode", lambda: "persistent")

    path = tmp_path / "10.0.0.5.jsonl"
    records = [_entry(i).to_dict() for i in range(200)]
    full = "".join(json.dumps(r, ensure_ascii=False) + "\n" for r in records)
    # имитация обрезки: файл начинается с середины первой записи
    path.write_text(full[len(full) // 2:], encoding="utf-8")
    got = hm.get("10.0.0.5", limit=50)
    assert len(got) > 0
    assert all(g.action_name.startswith("cmd_") for g in got)


# ── GUI-04: заливка большой страницы в data grid ────────────────────────────

def test_db_grid_set_model_large_page_keeps_data(qapp):
    columns = [
        {"name": f"col_{c}", "type": "text"} for c in range(8)
    ]
    rows = [
        tuple(f"v{r}_{c}" for c in range(8)) for r in range(5000)
    ]
    grid = _DataGrid()
    grid.set_model(columns, pk=[], rows=rows, readonly=True)
    assert grid.rowCount() == 5000
    assert grid.item(0, 0).text() == "v0_0"
    assert grid.item(4999, 7).text() == "v4999_7"
    assert grid.updatesEnabled(), "обновления обязаны вернуться после заливки"
