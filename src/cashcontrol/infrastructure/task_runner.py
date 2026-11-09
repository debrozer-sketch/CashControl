"""Запуск фоновых задач GUI без потери ссылки.

asyncio держит на задачу только слабую ссылку: если результат
``ensure_future`` не сохранить, задача может быть собрана сборщиком мусора
в любой момент, и действие молча оборвётся посреди выполнения, без ошибки
и без записи в журнал. Отдельный отказ задачи к тому же приводит к
предупреждению "Task exception was never retrieved".

``spawn`` удерживает задачу до завершения и гарантирует, что исключение
из неё будет залогировано, а не потеряно.

``shutdown`` — корректная остановка при выходе из приложения: отменяет
живые задачи, дожидается их фактического завершения с ограниченным
таймаутом и только потом очищает реестр. Новые задачи во время shutdown
не запускаются: их корутина закрывается, не выполнившись ни наполовину.
"""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING, Any

from cashcontrol.infrastructure.audit_logger import get_logger

if TYPE_CHECKING:
    from collections.abc import Coroutine

logger = get_logger()

__all__ = ["active_count", "cancel_all", "is_shutting_down", "shutdown", "spawn"]

# Ссылка на живые фоновые задачи. Уборка происходит в add_done_callback.
_background: set[asyncio.Task] = set()
_shutting_down = False


def is_shutting_down() -> bool:
    return _shutting_down


def spawn(coro: Coroutine[Any, Any, Any], *, label: str = "") -> asyncio.Task:
    """Запустить coroutine в фоне, удержав ссылку до завершения.

    Во время shutdown приложения новые задачи не стартуют: корутина
    закрывается методом close() — только чтобы не оставить never-awaited
    coroutine. ВАЖНО: close() не исполняет тело и вложенные finally
    корутины, гарантий очистки ресурсов он не даёт. Гарантией является
    сам запрет: до shutdown задачи не начинаются, ресурсы не
    захватываются.
    """
    global _shutting_down
    if _shutting_down:
        logger.warning(
            f"spawn отклонён: приложение завершается ({label or 'без имени'})"
        )
        coro.close()
        completed: asyncio.Task[Any] = asyncio.ensure_future(_completed())
        return completed
    task = asyncio.ensure_future(coro)
    _background.add(task)
    task.add_done_callback(_background.discard)
    task.add_done_callback(_report_failure)
    if label:
        task.set_name(label)
    return task


async def _completed() -> None:
    return None


def _report_failure(task: asyncio.Task) -> None:
    """Записать исключение из задачи, которая завершилась с ошибкой."""
    if task.cancelled():
        return
    exc = task.exception()
    if exc is None:
        return
    name = task.get_name()
    logger.error(f"Фоновая задача {name or '<без имени>'} завершилась с ошибкой: {exc}")


def cancel_all() -> None:
    """Отменить все живые фоновые задачи без ожидания (синхронный вариант).

    Реестр очищается сразу: ссылки на отменённые задачи больше не нужны,
    отмена не требует ожидания в синхронном контексте. Для корректного
    выхода из приложения используйте ``shutdown`` — он дожидается
    фактического завершения.
    """
    for task in list(_background):
        if not task.done():
            task.cancel()
    _background.clear()


async def shutdown(timeout: float = 5.0) -> int:
    """Остановить все фоновые задачи и дождаться их завершения.

    Отмена задачи не считается завершённой до фактического выхода из
    корутины: задача с finally-очисткой должна успеть её выполнить.
    Реестр очищается только после ожидания — неожиданные исключения
    задач не теряются (их собирает _report_failure).

    Управляющая задача, из которой вызван shutdown (обычно app-shutdown
    из closeEvent), исключается из отмены: cancel самого себя оборвал бы
    очистку на середине. Если она была зарегистрирована через spawn, она
    остаётся в реестре до своего фактического завершения — уборку делает
    обычный done-callback.

    Возвращает число задач, не уложившихся в таймаут.
    """
    global _shutting_down
    _shutting_down = True
    current = asyncio.current_task()
    # Управляющая задача должна остаться в реестре после очистки —
    # фиксируем её присутствие заранее: после clear() множество пусто
    keep_current = current is not None and current in _background
    tasks = [
        t for t in list(_background)
        if not t.done() and t is not current
    ]
    for task in tasks:
        task.cancel()
    if not tasks:
        _background.clear()
        if keep_current and current is not None:
            _background.add(current)
        return 0
    _done, pending = await asyncio.wait(tasks, timeout=timeout)
    if pending:
        names = ", ".join(t.get_name() or "<без имени>" for t in pending)
        logger.warning(
            f"Не завершились за {timeout}s фоновой задачи ({len(pending)}): "
            f"{names} — останавливаются принудительно"
        )
    _background.clear()
    # Управляющая задача остаётся зарегистрированной до своего конца:
    # done-callback удалит её, когда shutdown-корутина действительно выйдет
    if keep_current and current is not None:
        _background.add(current)
    return len(pending)


def active_count() -> int:
    return len(_background)
