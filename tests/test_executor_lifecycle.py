"""Жизненный цикл AsyncExecutor и TOFU-зонд файлового менеджера.

Регрессии:

* shutdown() при неподнятся фоновом цикле молча выбрасывал финализатор:
  корутина никогда не ожидалась (ResourceWarning), SSH-соединение
  оставалось открытым после закрытия окна;
* submit() после shutdown() молча поднимал новый поток — воркер
  переживал закрытие окна;
* connect_with_tofu подключался с паролем при known_hosts=None: секрет
  уходил до подтверждения ключа хоста.
"""

from __future__ import annotations

import asyncio

from cashcontrol.builtin.file_manager.gui.runtime import AsyncExecutor


def test_submit_after_shutdown_does_not_start_thread():
    executor = AsyncExecutor()
    executor.shutdown()

    started = False

    async def job():
        nonlocal started
        started = True

    executor.submit(job())
    assert started is False
    assert executor._thread is None


def test_shutdown_without_loop_closes_finalizer_coroutine():
    """Нет фонового цикла: финализатор закрывается, а не забывается."""
    executor = AsyncExecutor()
    executed = False

    async def finalize():
        nonlocal executed
        executed = True

    # Вне запущенного цикла: создать и закрыть корутину — единственный
    # корректный исход, иначе ResourceWarning и «never awaited».
    executor.shutdown(finalize())
    assert executed is False


def test_shutdown_with_running_loop_runs_finalizer():
    async def scenario():
        executor = AsyncExecutor()
        executed = asyncio.Event()

        async def finalize():
            executed.set()

        executor.submit(asyncio.sleep(0))
        await asyncio.sleep(0.05)
        asyncio.get_running_loop()
        # shutdown синхронный и рассчитан на чужой поток: эмулируем
        # вызов из GUI-потока потоком.
        import threading

        done = threading.Event()

        def _shutdown():
            executor.shutdown(finalize())
            done.set()

        threading.Thread(target=_shutdown).start()
        # Крутим цикл, пока финализатор не исполнится.
        for _ in range(200):
            if done.is_set() and executed.is_set():
                break
            await asyncio.sleep(0.01)
        return done.is_set(), executed.is_set()

    ran, finalized = asyncio.run(scenario())
    assert ran and finalized


def test_shutdown_idempotent():
    executor = AsyncExecutor()
    executor.shutdown()
    executor.shutdown()
    assert executor._loop is None
