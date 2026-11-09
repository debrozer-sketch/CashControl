from __future__ import annotations

import asyncio
import contextlib
import json
import os
import subprocess
import threading
import time
from typing import TYPE_CHECKING

from PySide6.QtCore import QObject, Signal

from cashcontrol.infrastructure.audit_logger import get_logger
from cashcontrol.infrastructure.config_manager import ConfigManager
from cashcontrol.infrastructure.path_resolver import get_sessions_file

if TYPE_CHECKING:
    from cashcontrol.gui.cash_session_widget import CashSessionWidget

logger = get_logger()

# Ожидание смерти VNC-процесса в waiter-потоке: terminate-фаза и kill-фаза.
# Popen.wait(timeout) ограничен на обеих платформах, поэтому поток не может
# остаться заблокированным дольше суммы. Константы на уровне модуля —
# для теста с процессом, игнорирующим оба сигнала.
_VNC_TERM_WAIT = 3.0
_VNC_KILL_WAIT = 1.0


class SessionManager(QObject):
    ping_status_changed = Signal(str, str)
    session_added = Signal(str)
    session_removed = Signal(str)

    def __init__(self, parent: QObject | None = None) -> None:
        super().__init__(parent)
        self._config = ConfigManager()
        self._sessions: dict[str, CashSessionWidget] = {}
        self._vnc_procs: dict[str, subprocess.Popen] = {}
        self._ping_tasks: dict[str, asyncio.Task] = {}
        self._ping_statuses: dict[str, str] = {}
        self._active_ip: str | None = None

    # ── Active session ───────────────────────────────────────

    @property
    def active_ip(self) -> str | None:
        return self._active_ip

    @active_ip.setter
    def active_ip(self, ip: str | None) -> None:
        self._active_ip = ip

    # ── Session management ───────────────────────────────────

    def add_session(self, ip: str, widget: CashSessionWidget) -> None:
        self._sessions[ip] = widget
        widget.set_vnc_process_sink(self.register_vnc)
        widget.watch_ping(self.ping_status_changed)
        self.session_added.emit(ip)

    def remove_session(self, ip: str) -> CashSessionWidget | None:
        widget = self._sessions.pop(ip, None)
        if widget:
            self.session_removed.emit(ip)
        return widget

    def get_session(self, ip: str) -> CashSessionWidget | None:
        return self._sessions.get(ip)

    def get_all_ips(self) -> list[str]:
        return list(self._sessions.keys())

    def has_session(self, ip: str) -> bool:
        return ip in self._sessions

    def session_count(self) -> int:
        return len(self._sessions)

    # ── Ping loop ────────────────────────────────────────────

    def start_ping(self, ip: str) -> None:
        if ip in self._ping_tasks:
            return
        task = asyncio.ensure_future(self._ping_loop(ip))
        self._ping_tasks[ip] = task

    def stop_ping(self, ip: str | None = None) -> None:
        if ip is None:
            return
        task = self._ping_tasks.pop(ip, None)
        if task and not task.done():
            task.cancel()
        self._ping_statuses.pop(ip, None)

    def set_ping_status(self, ip: str, status: str) -> None:
        self._ping_statuses[ip] = status
        self.ping_status_changed.emit(ip, status)

    async def _ping_loop(self, ip: str) -> None:
        interval = self._config.settings.connection.ping_interval
        try:
            while True:
                status = await self._do_ping(ip)
                self._ping_statuses[ip] = status
                self.ping_status_changed.emit(ip, status)
                await asyncio.sleep(interval)
        except asyncio.CancelledError:
            pass
        except Exception as e:
            logger.debug(f"Ping loop ended for {ip}: {e}")

    async def _do_ping(self, ip: str) -> str:
        import socket

        # Порт берётся из настроек: жёсткий 22 показывал «нет связи»
        # вкладке с кассой на нестандартном порту SSH
        port = self._config.settings.connection.ssh_port

        def _tcp_ping(host: str) -> float | None:
            t0 = time.monotonic()
            try:
                sock = socket.create_connection((host, port), timeout=1.5)
                sock.close()
                return (time.monotonic() - t0) * 1000
            except OSError:
                return None

        try:
            loop = asyncio.get_running_loop()
            elapsed = await loop.run_in_executor(None, _tcp_ping, ip)
            if elapsed is None:
                return "timeout"
            if elapsed < 300:
                return "ok"
            return "slow"
        except asyncio.CancelledError:
            raise
        except Exception as e:
            logger.debug(f"Ping error for {ip}: {e}")
            return "timeout"

    # ── VNC processes ────────────────────────────────────────

    def register_vnc(self, ip: str, proc: subprocess.Popen) -> None:
        """Запомнить внешний VNC-клиент, чтобы закрыть его вместе с вкладкой.

        Словарь _vnc_procs раньше нигде не наполнялся, из-за чего kill_vnc и
        kill_all_vnc работали с пустым набором, а просмотрщики переживали
        закрытие вкладки и выход из программы.
        """
        self.kill_vnc(ip)  # на тот же IP клиент уже может быть открыт
        self._vnc_procs[ip] = proc
        logger.debug(f"VNC process tracked for {ip} (pid={proc.pid})")

    def kill_vnc(self, ip: str) -> None:
        proc = self._vnc_procs.pop(ip, None)
        if proc is None:
            return
        try:
            if proc.poll() is None:
                proc.terminate()
                # Ожидание — в daemon-потоке: TerminateProcess на Windows
                # обычно мгновенен, но wait(timeout) в GUI-потоке держал
                # вкладку до трёх секунд, если клиент не уходит сразу.
                # Процесс не теряется: его дожидается поток и при отказе
                # уходит kill(), реестр уже чист.
                threading.Thread(
                    target=self._await_vnc_exit, args=(proc, ip), daemon=True
                ).start()
        except Exception as e:
            logger.warning(f"Error terminating VNC for {ip}: {e}")

    @staticmethod
    def _await_vnc_exit(proc: subprocess.Popen, ip: str) -> None:
        try:
            proc.wait(timeout=_VNC_TERM_WAIT)
            logger.info(f"VNC process terminated for {ip} (pid={proc.pid})")
        except subprocess.TimeoutExpired:
            try:
                proc.kill()
            except OSError:
                # процесс исчез между terminate и kill — выживать нечему
                logger.debug(f"VNC process {ip} already gone before kill")
            with contextlib.suppress(Exception):
                proc.wait(timeout=_VNC_KILL_WAIT)
            logger.warning(f"VNC process killed for {ip} (pid={proc.pid})")

    def kill_all_vnc(self) -> None:
        for ip in list(self._vnc_procs.keys()):
            self.kill_vnc(ip)

    def move_vnc(self, old_ip: str, new_ip: str) -> None:
        if old_ip in self._vnc_procs:
            self._vnc_procs[new_ip] = self._vnc_procs.pop(old_ip)

    # ── Session persistence ──────────────────────────────────

    def save_sessions(self) -> None:
        sessions_file = get_sessions_file()
        ips = list(self._sessions.keys())
        try:
            # Атомарная запись: обрыв посреди write_text оставил бы
            # sessions.json обрезанным, и все вкладки после перезапуска
            # пропадали. Рабочий файл заменяется только целым.
            tmp = sessions_file.with_name(
                f"{sessions_file.name}.{os.getpid()}.tmp"
            )
            try:
                tmp.write_text(json.dumps(ips, indent=2), encoding="utf-8")
                tmp.replace(sessions_file)
            except Exception:
                with contextlib.suppress(OSError):
                    tmp.unlink(missing_ok=True)
                raise
        except Exception as e:
            logger.error(f"Failed to save sessions: {e}")

    def restore_sessions(self) -> list[str]:
        sessions_file = get_sessions_file()
        if not sessions_file.exists():
            logger.debug("No sessions file found, skipping restore")
            return []
        try:
            data = json.loads(sessions_file.read_text(encoding="utf-8"))
            if not isinstance(data, list):
                return []
            return [ip.strip() for ip in data if isinstance(ip, str) and ip.strip()]
        except Exception as e:
            logger.error(f"Failed to restore sessions: {e}")
            return []

    # ── Cleanup ──────────────────────────────────────────────

    def cleanup(self) -> None:
        self.kill_all_vnc()

    async def shutdown(self, timeout: float = 6.0) -> None:
        """Полная остановка при выходе из приложения.

        Порядок важен: сначала запрещается новый фоновый ввод (пинги,
        задачи), затем рвутся соединения (sync abort — не ждёт мёртвый
        канал), и только потом ожидается фактический выход отменённых
        задач с ограниченным таймаутом. GUI-поток не блокируется: всё
        долгое — await с потолком времени.
        """
        ping_tasks = [t for t in self._ping_tasks.values() if not t.done()]
        for task in ping_tasks:
            task.cancel()
        self._ping_tasks.clear()
        self._ping_statuses.clear()

        widget_tasks = []
        for widget in list(self._sessions.values()):
            widget_tasks.extend(widget.cancel_background())

        self.kill_all_vnc()

        for widget in list(self._sessions.values()):
            # cleanup рвёт SSH и БД немедленно (sync abort/terminate):
            # задачи, ещё не увидевшие cancel, упрутся в мёртвое
            # соединение и выйдут быстро
            widget.cleanup()

        pending = [t for t in (*ping_tasks, *widget_tasks) if not t.done()]
        if pending:
            # Отмена — не завершение: задачи с finally-очисткой должны
            # выйти из корутин до quit(). Ожидание с потолком времени:
            # застрявшая задача не удержит приложение дольше timeout.
            await asyncio.wait(pending, timeout=timeout)
            unfinished = [t for t in pending if not t.done()]
            if unfinished:
                names = ", ".join(
                    t.get_name() or "<без имени>" for t in unfinished
                )
                logger.warning(
                    f"Shutdown: не завершились за {timeout}s задачи "
                    f"({len(unfinished)}): {names}"
                )
            else:
                logger.info("Shutdown: все задачи вкладок и пингов завершены")
        else:
            logger.info("Shutdown: все задачи вкладок и пингов завершены")

        from cashcontrol.infrastructure import task_runner

        await task_runner.shutdown(timeout=min(timeout, 3.0))
