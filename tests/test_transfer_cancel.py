"""Отмена выполняющейся передачи (TransferQueue.cancel).

Регрессия: cancel() выставлял только флаг-событие — выполняющийся раннер
о нём не узнавал и качал до конца; статус после завершения помечался
CANCELLED, хотя файлы были переданы. Теперь cancel() отменяет задачу
раннера: asyncio.CancelledError доходит до бэкенда, тот чистит
временные файлы, воркер продолжает обслуживать очередь.
"""

from __future__ import annotations

import asyncio

from cashcontrol.builtin.file_manager.models import (
    OperationCancelledError,
    TransferResult,
    TransferStatus,
)
from cashcontrol.builtin.file_manager.service import TransferQueue


def test_cancel_running_job_interrupts_runner():
    """Отмена рвёт работающий раннер за конечное время."""
    cancelled_flag: list[bool] = []

    async def runner(job):
        try:
            await asyncio.sleep(30)
        except asyncio.CancelledError:
            cancelled_flag.append(True)
            raise
        return TransferResult(operation="upload", transferred_files=1)

    async def scenario():
        queue = TransferQueue(concurrency=1)
        queue.start()
        job_id = queue.enqueue("upload", "big.tar", "/", runner)
        # Дождаться RUNNING.
        for _ in range(200):
            if queue._jobs[job_id].progress.status is TransferStatus.RUNNING:
                break
            await asyncio.sleep(0.01)
        assert queue.cancel(job_id) is True
        # Статус CANCELLED должен прийти от отмены задачи, а не от
        # завершения передачи.
        for _ in range(200):
            if queue._jobs[job_id].progress.status in (
                TransferStatus.CANCELLED,
                TransferStatus.FAILED,
            ):
                break
            await asyncio.sleep(0.01)
        await queue.stop()
        return queue._jobs[job_id].progress.status

    status = asyncio.run(scenario())
    assert status is TransferStatus.CANCELLED
    assert cancelled_flag == [True]


def test_cancelled_runner_reports_cancelled_not_completed():
    """После отмены статус не может стать COMPLETED, даже если раннер
    успел бы вернуть результат — shield/gather не теряет отмену."""

    async def runner(job):
        await asyncio.sleep(30)
        return TransferResult(operation="upload", transferred_files=1)

    async def scenario():
        queue = TransferQueue(concurrency=1)
        queue.start()
        job_id = queue.enqueue("upload", "f", "/", runner)
        for _ in range(200):
            if queue._jobs[job_id].progress.status is TransferStatus.RUNNING:
                break
            await asyncio.sleep(0.01)
        queue.cancel(job_id)
        for _ in range(200):
            if queue._jobs[job_id].progress.status is TransferStatus.CANCELLED:
                break
            await asyncio.sleep(0.01)
        await queue.stop()
        progress = queue._jobs[job_id].progress
        return progress.status, progress.error

    status, error = asyncio.run(scenario())
    assert status is TransferStatus.CANCELLED
    assert error


def test_worker_survives_job_cancellation():
    """Отмена job не убивает воркера: следующий job выполняется."""

    async def runner_slow(job):
        await asyncio.sleep(30)
        return TransferResult(operation="upload", transferred_files=0)

    async def runner_fast(job):
        return TransferResult(operation="upload", transferred_files=1)

    async def scenario():
        queue = TransferQueue(concurrency=1)
        queue.start()
        first = queue.enqueue("upload", "slow", "/", runner_slow)
        second = queue.enqueue("upload", "fast", "/", runner_fast)
        for _ in range(200):
            if queue._jobs[first].progress.status is TransferStatus.RUNNING:
                break
            await asyncio.sleep(0.01)
        queue.cancel(first)
        for _ in range(200):
            if queue._jobs[second].progress.status is TransferStatus.COMPLETED:
                break
            await asyncio.sleep(0.01)
        await queue.stop()
        return queue._jobs[second].progress.status

    status = asyncio.run(scenario())
    assert status is TransferStatus.COMPLETED


def test_operation_cancelled_error_marks_cancelled():
    """OperationCancelledError из раннера (abort пользователя) — CANCELLED."""

    async def runner(job):
        raise OperationCancelledError("Передача прервана пользователем")

    async def scenario():
        queue = TransferQueue(concurrency=1)
        queue.start()
        job_id = queue.enqueue("upload", "f", "/", runner)
        for _ in range(200):
            if queue._jobs[job_id].progress.status is TransferStatus.CANCELLED:
                break
            await asyncio.sleep(0.01)
        await queue.stop()
        return queue._jobs[job_id].progress.status

    status = asyncio.run(scenario())
    assert status is TransferStatus.CANCELLED
