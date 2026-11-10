from __future__ import annotations

import io
import logging
import os
import sys
from datetime import datetime, timedelta
from logging.handlers import RotatingFileHandler
from typing import Any

_LOGGER: logging.Logger | None = None

# Потолок журналов на диске: один файл дня — не больше _LOG_MAX_BYTES
# (плюс пара ротационных копий), файлы старше месяца удаляются при
# старте. Журналы — средство разбора инцидентов, а не архив.
_LOG_MAX_BYTES = 20 * 1024 * 1024
_LOG_BACKUPS = 2
_LOG_KEEP_DAYS = 30
_prune_done = False


def _prune_old_logs() -> None:
    """Удалить суточные логи старше _LOG_KEEP_DAYS. Один раз за процесс."""
    global _prune_done
    if _prune_done:
        return
    _prune_done = True
    try:
        from cashcontrol.infrastructure.path_resolver import get_logs_dir

        cutoff_dt = datetime.now() - timedelta(days=_LOG_KEEP_DAYS)
        cutoff = cutoff_dt.date()
        for path in get_logs_dir().glob("app_*.log*"):
            digits = path.name[4:12]
            try:
                file_date = datetime.strptime(digits, "%Y%m%d").date()
            except ValueError:
                continue  # ротационная копия .log.1 — удаляется с соседом
            if file_date < cutoff:
                path.unlink(missing_ok=True)
        # audit-файлы не имеют даты в имени: ротация только по размеру,
        # возраст — по mtime. Суффикс pid'а делает их per-pid, поэтому
        #.glob ловит и audit.log от старых версий, и audit_<pid>.log*.
        for path in get_logs_dir().glob("audit*.log*"):
            try:
                mtime = datetime.fromtimestamp(path.stat().st_mtime)
            except OSError:
                continue
            if mtime < cutoff_dt:
                path.unlink(missing_ok=True)
    except Exception:
        # Чистка не должна ломать запуск даже при недоступном каталоге.
        pass


def _make_console_tolerant(*streams: Any) -> None:
    """Разрешить потокам консоли печатать любой символ.

    Кодировка консоли Windows — cp1251, а символ ``⚠`` (U+26A0) в неё не
    входит. Поток с ``errors='strict'`` на таком символе роняет всю строку
    целиком: ``logging`` глотает исключение, печатает «Logging error» в
    stderr, а в консоль не попадает ничего. Журнал оператора молча терял
    ровно те строки, ради которых их и писали.

    ``backslashreplace`` печатает вместо символа его escape-последовательность
    и даёт строку целиком: ``\\u26a0`` читается и разбирается, потерянной
    строки нет. Сам символ в источнике сообщения не трогаем — там он
    уместен и виден пользователю.

    Перенастройка оборачивается в ``try``: под pytest, при перенаправлении
    и в ``pythonw`` поток может быть не текстовым обёрткой либо вообще
    отсутствовать, и логирование не должно из-за этого падать.
    """
    for stream in streams:
        reconfigure = getattr(stream, "reconfigure", None)
        if not callable(reconfigure):
            continue
        try:
            reconfigure(errors="backslashreplace")
        except (AttributeError, OSError, ValueError, io.UnsupportedOperation):
            # Поток перенастроить нельзя (буфер занят, поток не текстовый) —
            # логирование от этого переставать не должно.
            continue


def get_logger(name: str = "cashcontrol") -> logging.Logger:
    global _LOGGER
    if _LOGGER is not None:
        return _LOGGER

    from cashcontrol.infrastructure.path_resolver import get_logs_dir
    log_dir = get_logs_dir()
    # Суффикс pid: у каждого процесса свой файл. Общий RotatingFileHandler
    # двух экземпляров программы рвался посреди записи: первый процесс
    # переименовывал файл под вторым открытым дескриптором, на Windows
    # rename падал (файл занят), записи второго молча терялись. Просмотр
    # журналов собирает app_*.log целиком, суффикс ему не мешает.
    log_file = log_dir / (
        f"app_{datetime.now().strftime('%Y%m%d')}_{os.getpid()}.log"
    )

    # До создания обработчика: он захватывает объект потока, и перенастройка
    # того же объекта видна ему сразу. stderr — туда ``logging`` сам пишет
    # трассировку, когда запись не прошла.
    _make_console_tolerant(sys.stdout, sys.stderr)

    _LOGGER = logging.getLogger(name)
    _LOGGER.setLevel(logging.DEBUG)

    # Суточный DEBUG-лог без потолка за неделю активности уходит в сотни
    # мегабайт, а файлы от прошлых дней лежали вечно. Размер одного файла
    # ограничен ротацией, файлы старше месяца удаляются при старте.
    fh = RotatingFileHandler(
        log_file, maxBytes=_LOG_MAX_BYTES, backupCount=_LOG_BACKUPS,
        encoding="utf-8",
    )
    fh.setLevel(logging.DEBUG)
    ff = logging.Formatter("%(asctime)s | %(levelname)-8s | %(name)s | %(message)s")
    fh.setFormatter(ff)

    sh = logging.StreamHandler(sys.stdout)
    sh.setLevel(logging.INFO)
    sf = logging.Formatter("\x1b[32m%(asctime)s\x1b[0m | \x1b[1m%(levelname)-8s\x1b[0m | \x1b[1m%(message)s\x1b[0m")
    sh.setFormatter(sf)

    _LOGGER.addHandler(fh)
    _LOGGER.addHandler(sh)

    _LOGGER.info("Logger initialized")
    _prune_old_logs()
    return _LOGGER


def setup_logger() -> logging.Logger:
    """Initialize application logging. Idempotent."""
    return get_logger()


_audit_logger: logging.Logger | None = None


def get_audit_logger() -> logging.Logger:
    global _audit_logger
    if _audit_logger is not None:
        return _audit_logger

    from cashcontrol.infrastructure.path_resolver import get_logs_dir
    log_dir = get_logs_dir()
    # per-pid: тот же разъезд RotatingFileHandler, что и у основного
    # журнала; аудит как журнал инцидентов терять записи недопустимо.
    audit_file = log_dir / f"audit_{os.getpid()}.log"

    _audit_logger = logging.getLogger("audit")
    _audit_logger.setLevel(logging.INFO)

    # Аудит — журнал инцидентов: растёт медленно, но тоже без ротации
    # лежал вечно. 50 МБ хватает на годы действий; файлы дня main-лога
    # чистит _prune_old_logs.
    fh = RotatingFileHandler(
        audit_file, maxBytes=50 * 1024 * 1024, backupCount=2,
        encoding="utf-8",
    )
    fh.setLevel(logging.INFO)
    ff = logging.Formatter("%(asctime)s | %(message)s")
    fh.setFormatter(ff)
    _audit_logger.addHandler(fh)
    _audit_logger.propagate = False
    return _audit_logger


def audit_log(action_type: str, action_name: str, target: str = "", result: str = "", detail: str = "", **extra: Any) -> None:
    parts = [action_type, action_name]
    if target:
        parts.append(f"target={target}")
    if result:
        parts.append(f"result={result}")
    if detail:
        parts.append(f"detail={detail}")
    for k, v in extra.items():
        parts.append(f"{k}={v}")
    try:
        get_audit_logger().info(" | ".join(parts))
    except Exception:
        # Аудит объявлен средством разбора инцидентов, и молчаливая потеря
        # записи обесценивает его ровно тогда, когда он нужнее всего.
        # Логгер здесь и есть источник сбоя, поэтому идём в stderr.
        try:
            import sys

            print("AUDIT WRITE FAILED: " + " | ".join(parts), file=sys.stderr)
        except Exception:
            pass
