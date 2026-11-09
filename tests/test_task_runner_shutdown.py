"""CC-11: shutdown TaskRunner дожидается фактического завершения задач.

Было: cancel_all() отменял задачи, сразу чистил реестр и не ждал —
задачи с finally-очисткой обрывались посреди уборки, исключения
терялись. Стало: shutdown() отменяет, дожидается с таймаутом, реестр
чистится после; новые задачи во время shutdown не стартуют.
"""

from __future__ import annotations

import asyncio

import pytest

from cashcontrol.infrastructure import task_runner
from cashcontrol.infrastructure.task_runner import (
    active_count,
    cancel_all,
    is_shutting_down,
    shutdown,
    spawn,
)


@pytest.fixture(autouse=True)
def _clean():
    yield
    cancel_all()
    task_runner._shutting_down = False


async def test_shutdown_waits_for_finally_cleanup():
    """Задача с finally успевает дочистить ресурсы до выхода shutdown."""
    cleaned = asyncio.Event()

    async def _work():
        try:
            await asyncio.Event().wait()  # никогда
        finally:
            await asyncio.sleep(0.05)  # долгая очистка
            cleaned.set()

    spawn(_work())
    await asyncio.sleep(0.05)
    assert active_count() == 1

    await shutdown(timeout=2.0)
    assert cleaned.is_set(), "finally-очистка оборвана shutdown'ом"
    assert active_count() == 0


async def test_shutdown_reports_unfinished_tasks():
    """Задача, не уложившаяся в таймаут, фиксируется как незавершённая."""

    async def _stubborn():
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            await asyncio.sleep(5)  # игнорирует отмену дольше таймаута
            raise

    spawn(_stubborn())
    await asyncio.sleep(0.05)

    unfinished = await shutdown(timeout=0.2)
    assert unfinished == 1, "неуложившаяся задача должна быть посчитана"


async def test_shutdown_swallows_cancellation_gracefully():
    async def _cooperative():
        try:
            await asyncio.sleep(60)
        except asyncio.CancelledError:
            raise

    spawn(_cooperative())
    await asyncio.sleep(0)
    unfinished = await shutdown(timeout=2.0)
    assert unfinished == 0


async def test_shutdown_does_not_cancel_controller_task():
    """Управляющая shutdown-задача не отменяет саму себя.

    closeEvent запускает _final_shutdown через spawn; раньше
    task_runner.shutdown внутри неё отменял собственную задачу —
    очистка обрывалась посреди, QApplication.quit() не вызывался.
    """
    from cashcontrol.infrastructure import task_runner

    controller_cancelled = []

    async def _controller() -> int:
        try:
            return await task_runner.shutdown(timeout=2.0)
        except asyncio.CancelledError:
            controller_cancelled.append(True)
            raise

    task = spawn(_controller(), label="app-shutdown")
    unfinished = await task
    await asyncio.sleep(0)  # дать done-callback вычистить реестр

    assert controller_cancelled == [], "управляющая задача самoотменилась"
    assert not task.cancelled()
    assert unfinished == 0
    assert task_runner.active_count() == 0, (
        "реестр не очищен после фактического завершения управляющей задачи")


async def test_shutdown_cancels_other_tasks_but_runs_their_finally():
    from cashcontrol.infrastructure import task_runner

    finally_ran = []
    released = asyncio.Event()

    async def _worker():
        try:
            await asyncio.sleep(60)
        finally:
            finally_ran.append(True)
            released.set()

    async def _controller() -> int:
        return await task_runner.shutdown(timeout=2.0)

    task_runner._shutting_down = False
    spawn(_worker(), label="worker")
    await asyncio.sleep(0.05)

    controller = spawn(_controller(), label="app-shutdown")
    unfinished = await controller
    await released.wait()
    await controller  # управляющая задача завершилась штатно

    assert finally_ran == [True], "finally фоновой задачи не выполнен"
    assert unfinished == 0
    task_runner._shutting_down = False


async def test_shutdown_keeps_controller_registered_until_it_finishes():
    """Управляющая задача остаётся в реестре до фактического выхода."""
    from cashcontrol.infrastructure import task_runner

    async def _controller() -> int:
        unfinished = await task_runner.shutdown(timeout=2.0)
        # внутри shutdown (после clear) управляющая задача ещё в реестре
        was_registered = task in task_runner._background
        return unfinished, was_registered

    task_runner._shutting_down = False
    task = spawn(_controller(), label="app-shutdown")
    (unfinished, was_registered) = await task

    assert unfinished == 0
    assert was_registered, "управляющая задача выпала из реестра до завершения"
    await asyncio.sleep(0)
    assert task_runner.active_count() == 0


async def test_spawn_rejected_during_shutdown():
    """Новая задача во время shutdown не запускается, корутина закрывается."""
    started = asyncio.Event()

    async def _never():
        started.set()
        await asyncio.sleep(0)

    await shutdown(timeout=1.0)
    assert is_shutting_down()

    task = spawn(_never())
    await task
    assert not started.is_set(), "spawn во время shutdown должен быть отклонён"


async def test_double_shutdown_is_safe():
    async def _quick():
        await asyncio.sleep(0)

    spawn(_quick())
    await shutdown(timeout=2.0)
    unfinished = await shutdown(timeout=2.0)
    assert unfinished == 0 and active_count() == 0


async def test_task_exception_is_not_hidden_by_shutdown():
    """Неожиданное исключение задачи логируется, а не глотается."""
    from unittest.mock import patch

    errors = []

    async def _broken():
        raise RuntimeError("неожиданный сбой")

    spawn(_broken(), label="broken")
    with patch.object(task_runner.logger, "error",
                      side_effect=lambda m: errors.append(m)):
        await asyncio.sleep(0.05)
        await shutdown(timeout=2.0)
    assert any("broken" in m for m in errors), "исключение задачи потеряно"
