"""Межпроцессная файловая блокировка (msvcrt / flock).

Один контракт для всех общих файлов данных: known_hosts, история команд.
Возвращает True, если блокировка взята; False — при отказе (нет прав,
занято дольше таймаута). Вызывающий обязан при False перейти на
неблокирующую стратегию: допись в конец или перенос операции.

Дизайн: ровно один yield. Исключение из тела ``with`` должно дойти до
вызывающего неизменным — прежний вариант с ``yield`` в ``except``
превращал исключение вызывающего в RuntimeError (contextlib требует,
чтобы генератор после throw() завершился, а не yielded).
"""

from __future__ import annotations

import contextlib
import os
import time
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Iterator
    from pathlib import Path

# Deadline ожидания блокировки. Модульный атрибут — тесты подменяют
# на малое значение.
LOCK_TIMEOUT = 2.0
_POLL_INTERVAL = 0.02


def _try_lock(handle) -> None:
    if os.name == "nt":
        import msvcrt

        msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
    else:
        import fcntl

        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)


def _unlock(handle) -> None:
    if os.name == "nt":
        import msvcrt

        handle.seek(0)
        msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)
    else:
        import fcntl

        fcntl.flock(handle, fcntl.LOCK_UN)


@contextlib.contextmanager
def file_lock(lock_path: Path, timeout: float = LOCK_TIMEOUT) -> Iterator[bool]:
    """Захватить межпроцессную блокировку; yield-значение — статус захвата.

    На Windows msvcrt.locking и POSIX flock ждут одинаково: попытки с
    короткой паузой до deadline. Единое поведение нужно, чтобы второй
    процесс (portable-копия с флешки) не терял запись только потому,
    что платформа не умеет ждать.
    """
    handle = None
    locked = False
    try:
        # SIM115: файл должен жить всё время with-блока, закрытие —
        # в finally после разблокировки
        handle = open(lock_path, "a+")  # noqa: SIM115
    except Exception:
        handle = None
    if handle is not None:
        deadline = time.monotonic() + timeout
        while True:
            try:
                _try_lock(handle)
                locked = True
                break
            except OSError:
                if time.monotonic() >= deadline:
                    break
                time.sleep(_POLL_INTERVAL)
    try:
        yield locked
    finally:
        if handle is not None:
            with contextlib.suppress(Exception):
                if locked:
                    _unlock(handle)
            handle.close()
