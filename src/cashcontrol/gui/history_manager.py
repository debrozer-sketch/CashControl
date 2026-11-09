from __future__ import annotations

import contextlib
import json
import os
from collections import deque
from dataclasses import dataclass
from datetime import datetime
from typing import TYPE_CHECKING

from PySide6.QtCore import QObject, QTimer, Signal

from cashcontrol.infrastructure.audit_logger import get_logger
from cashcontrol.infrastructure.config_manager import ConfigManager
from cashcontrol.infrastructure.file_lock import file_lock
from cashcontrol.infrastructure.path_resolver import get_data_dir

logger = get_logger()

if TYPE_CHECKING:
    from pathlib import Path

# История каждого IP дописывается вечно (append-only jsonl), а get() читает
# файл в GUI-потоке при первом открытии палитры команд после перезапуска.
# limit=100 записей — это десятки килобайт; читать весь многолетний файл
# целиком незачем, читаем окно с хвостом.
_HISTORY_TAIL_BYTES = 256 * 1024

# RAM-потолок истории в памяти: живой сигнал и палитра работают с
# последними записями, старые вытесняются автоматически. Тысяча записей
# — порядка сотен килобайт на вкладку, больше оператору не видно.
_MEMORY_CAP = 1000

# Политика хранения на диске: jsonl подрезается при превышении 5 МБ
# до последнего 1 МБ. История — справочник последних команд, а не
# аудит (аудит ведётся отдельно в audit-журнале), многолетний рост
# файла смысла не имеет и замедлял бы хвостовое чтение.
_TRIM_THRESHOLD_BYTES = 5 * 1024 * 1024
_TRIM_KEEP_BYTES = 1 * 1024 * 1024


def _trim_jsonl_file(path: Path) -> bool:
    """Подрезать разросшийся append-only jsonl до хвостового окна.

    Атомарность: полная запись во временный файл + replace — обрыв на
    середине не оставляет повреждённый файл истории. Имя tmp уникально
    по pid: два процесса не перемешивают свои заготовки. Замена проходит
    под межпроцессной блокировкой вместе с append (flush): без неё
    второй процесс дописывал бы в старый inode и терял строки при
    replace — и наоборот, trim затирал бы только что дописанное.
    """
    try:
        size = path.stat().st_size
        if size <= _TRIM_THRESHOLD_BYTES:
            return False
    except OSError:
        return False
    tmp = path.with_suffix(f".jsonl.{os.getpid()}.tmp")
    lock_path = path.with_suffix(".jsonl.lock")
    with file_lock(lock_path) as locked:
        if not locked:
            # Файл занят другим процессом дольше дедлайна: подрезка не
            # критична, файл подрежется при следующем превышении.
            return False
        try:
            with path.open("rb") as src:
                src.seek(size - _TRIM_KEEP_BYTES)
                data = src.read()
            newline = data.find(b"\n")
            if newline != -1:
                data = data[newline + 1:]
            tmp.write_bytes(data)
            tmp.replace(path)
            logger.info(f"History trimmed: {path.name} {size} -> {len(data)} bytes")
            return True
        except OSError:
            logger.exception(f"History trim failed for {path.name}")
            with contextlib.suppress(OSError):
                tmp.unlink(missing_ok=True)
            return False


def _read_jsonl_tail(path: Path, limit: int, tail_bytes: int) -> list[str]:
    """Последние строки jsonl без чтения всего файла.

    Окно может начинаться с середины строки — такая строка выбрасывается:
    битый JSON и так отфильтровался бы, но проще срезать сразу.
    """
    with path.open("rb") as f:
        f.seek(0, 2)
        size = f.tell()
        window = min(size, max(tail_bytes, limit * 4096))
        f.seek(size - window)
        data = f.read()
    lines = data.decode("utf-8", errors="replace").splitlines()
    if size > window and lines:
        lines = lines[1:]
    return [line for line in lines if line.strip()]


@dataclass
class HistoryEntry:
    timestamp: datetime
    action_name: str
    result: str
    details: str
    ip: str

    def to_dict(self) -> dict:
        return {
            "timestamp": self.timestamp.isoformat(),
            "action_name": self.action_name,
            "result": self.result,
            "details": self.details,
            "ip": self.ip,
        }

    @classmethod
    def from_dict(cls, d: dict) -> HistoryEntry:
        return cls(
            timestamp=datetime.fromisoformat(d["timestamp"]),
            action_name=d["action_name"],
            result=d["result"],
            details=d.get("details", ""),
            ip=d["ip"],
        )


class HistoryManager(QObject):
    entry_added = Signal(str, object)
    _instance: HistoryManager | None = None

    @classmethod
    def instance(cls) -> HistoryManager:
        if cls._instance is None:
            cls._instance = HistoryManager()
        return cls._instance

    def __init__(self) -> None:
        super().__init__()
        self._memory: dict[str, deque[HistoryEntry]] = {}
        # Батч-запись: строки копятся в очереди и сбрасываются на диск
        # одним append'ом (таймер 500 мс или 10 записей — что раньше).
        self._pending_lines: dict[str, list[str]] = {}
        self._flush_timer = QTimer(self)
        self._flush_timer.setSingleShot(True)
        self._flush_timer.setInterval(500)
        self._flush_timer.timeout.connect(self.flush)

    def _mode(self) -> str:
        try:
            return ConfigManager().settings.general.history_mode
        except Exception:
            return "session"

    def _history_dir(self) -> Path:
        d = get_data_dir() / "history"
        d.mkdir(parents=True, exist_ok=True)
        return d

    def add(self, ip: str, entry: HistoryEntry) -> None:
        if ip not in self._memory:
            self._memory[ip] = deque(maxlen=_MEMORY_CAP)
        self._memory[ip].append(entry)
        if self._mode() == "persistent":
            line = json.dumps(entry.to_dict(), ensure_ascii=False) + "\n"
            lines = self._pending_lines.setdefault(ip, [])
            lines.append(line)
            if len(lines) >= 10:
                self.flush()
            elif not self._flush_timer.isActive():
                self._flush_timer.start()
        self.entry_added.emit(ip, entry)

    def flush(self) -> None:
        """Сбросить очередь на диск (один append на IP).

        Append проходит под той же межпроцессной блокировкой, что и trim:
        параллельный процесс с replace не должен проглотить дописанные
        строки. Строки, записать которые не удалось (файл занят, диск),
        возвращаются в очередь — потерять их молча нельзя.
        """
        self._flush_timer.stop()
        if not self._pending_lines:
            return
        pending, self._pending_lines = self._pending_lines, {}
        for ip, lines in pending.items():
            try:
                path = self._history_dir() / f"{ip.replace(':', '_')}.jsonl"
                lock_path = path.with_suffix(".jsonl.lock")
                with file_lock(lock_path) as locked:
                    if not locked:
                        logger.warning(
                            "History flush: файл %s занят другим процессом, "
                            "запись отложена", path.name,
                        )
                        self._requeue(ip, lines)
                        continue
                    with path.open("a", encoding="utf-8") as f:
                        f.write("".join(lines))
            except Exception:
                logger.exception(f"History flush failed for {ip}")
                self._requeue(ip, lines)
                continue
            _trim_jsonl_file(path)

    def _requeue(self, ip: str, lines: list[str]) -> None:
        """Вернуть незаписанные строки в начало очереди (порядок важен)."""
        self._pending_lines[ip] = lines + self._pending_lines.get(ip, [])

    def get(self, ip: str, limit: int = 100) -> list[HistoryEntry]:
        entries = self._memory.get(ip, ())
        # В persistent-режиме живём из памяти (совпадает с live-сигналом),
        # файл служит только для восстановления после перезапуска.
        if not entries and self._mode() == "persistent":
            return self._load_from_file(ip, limit)
        return list(reversed(list(entries)[-limit:]))

    def clear(self, ip: str) -> None:
        self._memory.pop(ip, None)
        self._pending_lines.pop(ip, None)
        if self._mode() == "persistent":
            f = self._history_dir() / f"{ip.replace(':', '_')}.jsonl"
            f.unlink(missing_ok=True)

    def _load_from_file(self, ip: str, limit: int) -> list[HistoryEntry]:
        path = self._history_dir() / f"{ip.replace(':', '_')}.jsonl"
        if not path.exists():
            return list(self._memory.get(ip, ()))[-limit:]
        lines = _read_jsonl_tail(path, limit, _HISTORY_TAIL_BYTES)
        entries = []
        for line in lines[-limit:]:
            try:
                entries.append(HistoryEntry.from_dict(json.loads(line)))
            except Exception:
                continue
        return list(reversed(entries))


def get_history_manager() -> HistoryManager:
    return HistoryManager.instance()
