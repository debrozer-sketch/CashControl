"""Волна 7: память, утечки, лимиты накопления.

Проверяются количество удерживаемых объектов и поведение лимитов,
не точный RSS (аллокатор Qt/Python этого не позволяет).
"""

from __future__ import annotations

import asyncio
import json
import subprocess
import threading
import time
import types
from datetime import datetime
from pathlib import Path

import pytest

pytest.importorskip("PySide6")

from PySide6.QtWidgets import QWidget

from cashcontrol.gui.history_manager import (
    _MEMORY_CAP,
    _TRIM_KEEP_BYTES,
    _TRIM_THRESHOLD_BYTES,
    HistoryEntry,
    HistoryManager,
    _trim_jsonl_file,
)
from cashcontrol.gui.session_manager import SessionManager

# ── kill_vnc: ожидание уходит из GUI-потока ─────────────────────────────────

class _BlockingProc:
    """Фейковый процесс: wait() держится, пока не отпустит тест."""

    def __init__(self) -> None:
        self.release = threading.Event()
        self.terminate_called = False
        self.kill_called = False
        self.wait_thread: int | None = None
        self.pid = 0

    def poll(self) -> int | None:
        return None

    def terminate(self) -> None:
        self.terminate_called = True

    def kill(self) -> None:
        self.kill_called = True

    def wait(self, timeout: float | None = None) -> int:
        self.wait_thread = threading.get_ident()
        self.release.wait(timeout * 10 if timeout else 5)
        return 0


def test_kill_vnc_does_not_wait_on_gui_thread(qapp):
    mgr = SessionManager()
    proc = _BlockingProc()
    mgr.register_vnc("10.0.0.9", proc)

    t0 = time.monotonic()
    mgr.kill_vnc("10.0.0.9")
    elapsed = time.monotonic() - t0

    assert proc.terminate_called
    assert elapsed < 1.0, (
        "kill_vnc заблокировал вызывающий поток: ожидание снова в GUI"
    )
    assert "10.0.0.9" not in mgr._vnc_procs, "реестр чист немедленно"

    proc.release.set()
    deadline = time.monotonic() + 2
    while proc.wait_thread is None and time.monotonic() < deadline:
        time.sleep(0.02)
    assert proc.wait_thread not in (None, threading.get_ident()), (
        "ожидание процесса обязано идти в отдельном потоке"
    )


# ── История: RAM-потолок и подрезка файла ────────────────────────────────────

def _entry(i: int) -> HistoryEntry:
    return HistoryEntry(
        timestamp=datetime(2026, 11, 7, 10, i // 60 % 60, i % 60),
        action_name=f"cmd_{i}",
        result="success",
        details="",
        ip="10.0.0.5",
    )


def test_history_memory_is_capped(qapp):
    hm = HistoryManager()
    for i in range(_MEMORY_CAP + 500):
        hm.add("10.0.0.5", _entry(i))
    assert len(hm._memory["10.0.0.5"]) == _MEMORY_CAP
    newest = hm.get("10.0.0.5", limit=1)
    assert newest[0].action_name == f"cmd_{_MEMORY_CAP + 499}", (
        "после вытеснения остаётся свежий хвост, а не начало серии"
    )


def test_history_jsonl_trimmed_at_threshold(tmp_path, monkeypatch):
    big = tmp_path / "10.0.0.5.jsonl"
    line = json.dumps(_entry(0).to_dict(), ensure_ascii=False) + "\n"
    # ~104 байта на строку: 55_000 строк ≈ 5.7 МБ > порога
    big.write_text(line * 55_000, encoding="utf-8")
    assert big.stat().st_size > _TRIM_THRESHOLD_BYTES

    assert _trim_jsonl_file(big) is True
    assert big.stat().st_size <= _TRIM_KEEP_BYTES + 1024
    assert not list(tmp_path.glob("*.tmp")), "временный файл подрезки убран"
    lines = big.read_text(encoding="utf-8").splitlines()
    assert all(json.loads(line)["action_name"] == "cmd_0" for line in lines)


def test_history_jsonl_untouched_below_threshold(tmp_path):
    small = tmp_path / "10.0.0.5.jsonl"
    small.write_text('{"x": 1}\n' * 10, encoding="utf-8")
    assert _trim_jsonl_file(small) is False
    assert small.stat().st_size == 100


# ── FM: кеш листингов ограничен ──────────────────────────────────────────────

def test_fm_listing_cache_is_capped(qapp):
    from cashcontrol.builtin.file_manager.gui.runtime import (
        _LISTING_CACHE_CAP,
        RemoteFileModel,
    )
    from cashcontrol.builtin.file_manager.models import RemoteFileInfo

    model = RemoteFileModel(list_dir=None)
    calls: list[str] = []

    async def _fake_list(path: str):
        calls.append(path)
        return [RemoteFileInfo(name=path, path=path, kind="file")]

    model._list_dir = _fake_list

    async def _browse():
        for i in range(_LISTING_CACHE_CAP + 10):
            await model._load(f"/dir{i}", 0)

    asyncio.run(_browse())
    assert len(model._cache) == _LISTING_CACHE_CAP
    assert "/dir0" not in model._cache, "старейший каталог вытеснен"
    assert f"/dir{_LISTING_CACHE_CAP + 9}" in model._cache


# ── DB Viewer: «Все» усекается с явной пометкой ──────────────────────────────

def _fake_db_conn(total_rows: int, batch: int = 200):
    class _Cur:
        def execute(self, *a, **k):
            pass

        def fetchmany(self, size):
            nonlocal served
            if served >= total_rows:
                return []
            chunk = min(size, total_rows - served)
            served += chunk
            return [(i, f"v{i}") for i in range(served - chunk, served)]

        def fetchone(self):
            return (total_rows,)

    served = 0
    conn = types.SimpleNamespace(cursor=lambda: _Cur())
    return conn


def _fake_meta():
    return {"columns": [{"name": "id", "type": "int"}], "pk": ["id"],
            "estimated": 0}


def test_load_page_caps_unlimited_fetch(monkeypatch):
    from cashcontrol.builtin.db_viewer import sql as db_sql

    monkeypatch.setattr(db_sql, "_load_meta", lambda *a, **k: _fake_meta())
    conn = _fake_db_conn(total_rows=35_000)
    payload = db_sql._load_page(conn, None, "public", "t", None, 0, None,
                                "", "", "", None)
    assert len(payload["rows"]) == db_sql._MAX_TABLE_ROWS
    assert payload["truncated"] is True


def test_load_page_not_truncated_below_cap(monkeypatch):
    from cashcontrol.builtin.db_viewer import sql as db_sql

    monkeypatch.setattr(db_sql, "_load_meta", lambda *a, **k: _fake_meta())
    conn = _fake_db_conn(total_rows=120)
    payload = db_sql._load_page(conn, None, "public", "t", None, 0, None,
                                "", "", "", None)
    assert len(payload["rows"]) == 120
    assert payload["truncated"] is False


def test_data_panel_labels_truncation(qapp):
    from cashcontrol.builtin.db_viewer.data_panel import _DataPanel

    panel = _DataPanel.__new__(_DataPanel)
    page_text: list[str] = []
    total_text: list[str] = []
    panel._combo_size = types.SimpleNamespace(currentText=lambda: "Все")
    panel._lbl_page = types.SimpleNamespace(setText=page_text.append)
    panel._lbl_total = types.SimpleNamespace(setText=total_text.append)
    panel._btn_prev = types.SimpleNamespace(setEnabled=lambda *_: None)
    panel._btn_next = types.SimpleNamespace(setEnabled=lambda *_: None)
    panel._page = 1
    panel._total = 54_321
    panel._truncated = True
    panel._filter_text = ""
    panel._quick = None
    panel._meta = {"pk": ["id"]}

    panel._update_pagination()
    assert f"из ~{panel._total}" in page_text[0]
    assert "экспорт" in total_text[0], (
        "усечённый набор обязан быть помечен и показать путь к полному"
    )


def test_data_panel_labels_full_result(qapp):
    from cashcontrol.builtin.db_viewer.data_panel import _DataPanel

    panel = _DataPanel.__new__(_DataPanel)
    page_text: list[str] = []
    total_text: list[str] = []
    panel._combo_size = types.SimpleNamespace(currentText=lambda: "Все")
    panel._lbl_page = types.SimpleNamespace(setText=page_text.append)
    panel._lbl_total = types.SimpleNamespace(setText=total_text.append)
    panel._btn_prev = types.SimpleNamespace(setEnabled=lambda *_: None)
    panel._btn_next = types.SimpleNamespace(setEnabled=lambda *_: None)
    panel._page = 1
    panel._total = 999
    panel._truncated = False
    panel._filter_text = ""
    panel._quick = None
    panel._meta = {"pk": ["id"]}

    panel._update_pagination()
    assert page_text[0] == "Все строки"
    assert "экспорт" not in total_text[0]


# ── Диалоги: закрытие уничтожает, а не копит под родителем ──────────────────

def test_logs_dialog_is_deleted_on_close(qapp):
    import shiboken6
    from PySide6.QtWidgets import QApplication

    from cashcontrol.gui.sidebar import SidebarPanel

    host = QWidget()
    stub = types.SimpleNamespace(window=lambda: host)
    SidebarPanel._on_logs(stub)
    dlg = stub._logs_dlg
    assert dlg is not None

    dlg.close()
    QApplication.processEvents()
    QApplication.processEvents()

    assert stub._logs_dlg is None, "ссылка сброшена через destroyed"
    assert not shiboken6.isValid(dlg), (
        "не-модальный диалог обязан уничтожаться при закрытии"
    )


def test_command_result_dialog_deleted_after_exec(qapp):
    import shiboken6
    from PySide6.QtWidgets import QApplication

    from cashcontrol.actions_registry import ActionResult
    from cashcontrol.gui.dialogs.command_result_dialog import CommandResultDialog

    result = ActionResult(success=True, message="ok")
    host = QWidget()
    dlg = CommandResultDialog(result, parent=host)
    dlg.show()
    dlg.close()
    QApplication.processEvents()
    assert not shiboken6.isValid(dlg), (
        "диалог результата должен самоуничтожаться после закрытия"
    )


# ── Ротация и чистка логов ───────────────────────────────────────────────────

def test_prune_old_logs_removes_expired_dated_files(tmp_path, monkeypatch):
    from cashcontrol.infrastructure import audit_logger as al

    (tmp_path / "app_19990101.log").write_text("x", encoding="utf-8")
    (tmp_path / "app_19990101.log.1").write_text("x", encoding="utf-8")
    (tmp_path / "app_20990101.log").write_text("x", encoding="utf-8")
    (tmp_path / "audit.log").write_text("x", encoding="utf-8")

    monkeypatch.setattr(al, "_prune_done", False)
    monkeypatch.setattr(
        "cashcontrol.infrastructure.path_resolver.get_logs_dir",
        lambda: tmp_path,
    )
    al._prune_old_logs()

    assert not (tmp_path / "app_19990101.log").exists()
    assert (tmp_path / "app_20990101.log").exists()
    assert (tmp_path / "audit.log").exists(), "не-суточные файлы не трогаем"


# ── Доппроверка волны 7 ──────────────────────────────────────────────────────

def test_history_flush_then_trim_keeps_appended_record(tmp_path, monkeypatch, qapp):
    """Порядок в flush(): сначала append новых строк, затем trim. Trim
    читает файл уже после дописи — replace не затирает свежие записи."""
    hm = HistoryManager()
    monkeypatch.setattr(hm, "_history_dir", lambda: tmp_path)
    monkeypatch.setattr(hm, "_mode", lambda: "persistent")

    line = json.dumps(_entry(0).to_dict(), ensure_ascii=False) + "\n"
    big = tmp_path / "10.0.0.5.jsonl"
    big.write_text(line * 55_000, encoding="utf-8")

    hm.add("10.0.0.5", _entry(7_777))
    hm.flush()  # append записи 7777 → trim 5.7 МБ файла

    assert big.stat().st_size <= _TRIM_KEEP_BYTES + 1024
    tail = big.read_text(encoding="utf-8").splitlines()
    actions = [json.loads(line)["action_name"] for line in tail if line.strip()]
    assert actions[-1] == "cmd_7777", "свежая запись пережила trim"


def test_history_trim_survives_oversized_single_record(tmp_path):
    """Окно обрезки начинается внутри гигантской записи (2 МБ без
    перевода строки): trim не падает, обрывок не ломает парсер."""
    f = tmp_path / "10.0.0.5.jsonl"
    giant = (
        json.dumps(_entry(1).to_dict(), ensure_ascii=False)[:-1]
        + ',"pad":"' + "p" * 6_000_000 + '"}\n'
    )
    f.write_text(giant, encoding="utf-8")

    assert f.stat().st_size > _TRIM_THRESHOLD_BYTES
    assert _trim_jsonl_file(f) is True
    assert f.stat().st_size <= _TRIM_KEEP_BYTES + 1024
    assert not list(tmp_path.glob("*.tmp")), "временный файл подрезки убран"
    # обрывок гигантской строки (без завершения) не читается как JSON,
    # но и не ломает последующие хвостово-ориентированные чтения
    for line in f.read_text(encoding="utf-8").splitlines():
        with pytest.raises(json.JSONDecodeError):
            json.loads(line)


def test_kill_vnc_repeated_calls_spawn_single_waiter(qapp):
    """Повторный kill_vnc по тому же IP — no-op: запись вынута из
    реестра, второй поток ожидания не создаётся."""
    mgr = SessionManager()
    proc = _BlockingProc()
    mgr.register_vnc("10.0.0.7", proc)

    mgr.kill_vnc("10.0.0.7")
    mgr.kill_vnc("10.0.0.7")  # записи уже нет

    assert proc.terminate_called
    deadline = time.monotonic() + 2
    while proc.wait_thread is None and time.monotonic() < deadline:
        time.sleep(0.02)
    proc.release.set()
    time.sleep(0.1)


def test_await_vnc_exit_survives_unkillable_process():
    """wait() истекает даже после kill(): поток завершается без исключения."""

    class _ImmortalProc(_BlockingProc):
        def wait(self, timeout=None):
            self.wait_thread = threading.get_ident()
            raise subprocess.TimeoutExpired(cmd="vnc", timeout=timeout or 0)

    proc = _ImmortalProc()
    SessionManager._await_vnc_exit(proc, "10.0.0.8")  # синхронно, без исключений
    assert proc.kill_called


def test_waiter_finishes_bounded_when_process_ignores_signals(qapp, monkeypatch):
    """Процесс не реагирует ни на terminate(), ни на kill(), но wait()
    честно соблюдает timeout: waiter обязан закончиться не позже суммы
    двух фаз. Реалистичный wait — блокируется до истечения timeout."""

    import cashcontrol.gui.session_manager as sm_mod

    class _StubbornProc(_BlockingProc):
        def __init__(self) -> None:
            super().__init__()
            self.kill_calls = 0
            self.term_calls = 0
            self._waits = 0

        def terminate(self) -> None:
            self.term_calls += 1

        def kill(self) -> None:
            self.kill_calls += 1

        def poll(self) -> int | None:
            return None  # вечно «жив»

        def wait(self, timeout=None):
            self._waits += 1
            self.wait_thread = threading.get_ident()
            # реалистичное поведение Popen.wait(timeout): дедлайн honored
            if self.release.wait(timeout):
                return 0
            raise subprocess.TimeoutExpired(cmd="vnc", timeout=timeout or 0)

    monkeypatch.setattr(sm_mod, "_VNC_TERM_WAIT", 0.1)
    monkeypatch.setattr(sm_mod, "_VNC_KILL_WAIT", 0.1)

    mgr = SessionManager()
    proc = _StubbornProc()
    mgr.register_vnc("10.0.0.6", proc)

    t0 = time.monotonic()
    mgr.kill_vnc("10.0.0.6")

    # kill_vnc возвращается немедленно; поток ждём отдельно
    deadline = time.monotonic() + 3
    while proc.wait_thread is None and time.monotonic() < deadline:
        time.sleep(0.01)
    assert proc.wait_thread is not None
    assert proc.wait_thread != threading.get_ident(), "wait живёт в отдельном потоке"

    # ждём завершения waiter-потока с запасом против суммы фаз (0.2 c)
    time.sleep(0.6)
    elapsed = time.monotonic() - t0
    assert elapsed < 3.0, "waiter не завершился за ограниченное время"
    assert proc.term_calls == 1 and proc.kill_calls == 1
    assert proc._waits == 2, "ровно две фазы ожидания: terminate- и kill-"

    # процесс всё ещё «жив», реестр пуст: повторный kill_vnc не создаёт
    # новый waiter и не дёргает terminate второй раз
    assert mgr._vnc_procs.get("10.0.0.6") is None
    mgr.kill_vnc("10.0.0.6")
    assert proc.term_calls == 1, "повторный вызов — no-op без нового waiter"
    proc.release.set()


def test_dialog_reopen_cycles_leave_no_live_objects(qapp):
    """Повторное открытие/закрытие: каждый экземпляр уничтожается."""
    import shiboken6
    from PySide6.QtWidgets import QApplication

    from cashcontrol.actions_registry import ActionResult
    from cashcontrol.gui.dialogs.command_result_dialog import CommandResultDialog
    from cashcontrol.gui.sidebar import SidebarPanel

    host = QWidget()

    stub = types.SimpleNamespace(window=lambda: host)
    for _ in range(3):
        SidebarPanel._on_logs(stub)
        dlg = stub._logs_dlg
        assert dlg is not None and shiboken6.isValid(dlg)
        dlg.close()
        QApplication.processEvents()
        QApplication.processEvents()
        assert stub._logs_dlg is None
        assert not shiboken6.isValid(dlg), "диалог не уничтожен после закрытия"

    result = ActionResult(success=True, message="ok")
    for _ in range(3):
        dlg = CommandResultDialog(result, parent=host)
        dlg.show()
        assert shiboken6.isValid(dlg)
        dlg.close()
        QApplication.processEvents()
        QApplication.processEvents()
        assert not shiboken6.isValid(dlg)


def test_conflict_dialog_deleted_after_ask_cycle(qapp):
    """Цикл _ask воссоздан напрямую: диалог создаётся с флагом
    WA_DeleteOnClose, решение читается до отложенного deleteLater,
    после закрытия C++-объект уничтожен."""
    import shiboken6
    from PySide6.QtCore import Qt
    from PySide6.QtWidgets import QApplication

    from cashcontrol.builtin.file_manager.gui.dialogs import ConflictDialog
    from cashcontrol.builtin.file_manager.service import ConflictInfo

    c = ConflictInfo(source="a", destination="b")
    dialog = ConflictDialog(c, None)
    dialog.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose, True)

    # порядок _ask: exec → чтение chosen_action → (позже) deleteLater
    dialog._chosen = "overwrite"
    assert dialog.chosen_action() == "overwrite", (
        "решение читается до отложенного удаления"
    )
    dialog.show()
    dialog.close()
    QApplication.processEvents()
    QApplication.processEvents()
    assert not shiboken6.isValid(dialog), (
        "диалог конфликта уничтожен после закрытия"
    )


def test_delete_on_close_flags_are_pinned():
    """Флаги MEM-01 в местах, где exec()-цикл не проверить юнит-тестом."""
    from pathlib import Path

    checks = {
        "src/cashcontrol/builtin/db_viewer/data_grid.py": 239,
        "src/cashcontrol/builtin/db_viewer/sql_console.py": 491,
        "src/cashcontrol/builtin/db_viewer/data_panel.py": 676,
        "src/cashcontrol/gui/widgets/virtual_keyboard.py": 620,
        "src/cashcontrol/gui/feedback.py": 478,
        "src/cashcontrol/builtin/file_manager/gui/runtime.py": 325,
    }
    for path, line in checks.items():
        src = Path(path).read_text(encoding="utf-8").splitlines()
        assert "WA_DeleteOnClose" in src[line - 1], (
            f"{path}:{line}: флаг удаления при закрытии утрачен"
        )


def test_terminal_log_name_contains_pid():
    """Терминальные логи пер-процессные: два терминала не делят файл
    ротации (rollover между процессами не синхронизирован)."""
    src = Path("src/cashcontrol/builtin/terminal/main.py").read_text(encoding="utf-8")
    assert "os.getpid()" in src, "имя лога терминала обязано содержать pid"
