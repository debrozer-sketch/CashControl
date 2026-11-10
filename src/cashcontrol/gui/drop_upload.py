"""Миксин drag&drop-загрузки: файлы из рабочего стола прямо на кассу.

Загрузка идёт по отдельному соединению с ретраями: SSH-сервер TinyCore
не выдерживает два одновременных подключения, поэтому между попытками
пауза, а сама передача не мешает сборщику информации.
"""

from __future__ import annotations

import asyncio
import logging
from pathlib import Path
from typing import TYPE_CHECKING

from cashcontrol.gui import feedback
from cashcontrol.gui.notification_manager import Level
from cashcontrol.infrastructure.audit_logger import audit_log
from cashcontrol.infrastructure.task_runner import spawn

if TYPE_CHECKING:
    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    _Base = CashSessionWidget
else:
    _Base = object

logger = logging.getLogger("cashcontrol.gui.cash_session_widget")

# Задержки между попытками подключения для управления файлами.
TRANSFER_CONNECT_DELAYS = (0.0, 2.5, 5.0)


class DropUploadMixin(_Base):
    """Методы drag&drop-загрузки; всё состояние живёт в CashSessionWidget."""

    # ── Drag & drop: отправка файла на кассу ─────────────────────────────

    def dragEnterEvent(self, event) -> None:
        if self._can_accept_drop(event):
            event.acceptProposedAction()

    def dragMoveEvent(self, event) -> None:
        if self._can_accept_drop(event):
            event.acceptProposedAction()

    def dropEvent(self, event) -> None:
        if not self._can_accept_drop(event):
            return
        mime = event.mimeData()
        if mime is None or not mime.hasUrls():
            return
        paths = [
            url.toLocalFile()
            for url in mime.urls()
            if url.isLocalFile() and url.toLocalFile()
        ]
        if not paths:
            return
        event.acceptProposedAction()
        self.upload_dropped_files(paths)

    @staticmethod
    def _can_accept_drop(event) -> bool:
        mime = event.mimeData()
        if mime is None or not mime.hasUrls():
            return False
        return any(url.isLocalFile() for url in mime.urls())

    def _drop_upload_dir(self) -> str:
        """Каталог назначения из настроек, по умолчанию /home/tc/storage."""
        from cashcontrol.infrastructure.config_manager import ConfigManager

        return (
            ConfigManager().settings.builtin.file_manager_start_dir
            or "/home/tc/storage"
        )

    def upload_dropped_files(self, local_paths: list[str]) -> None:
        """Отправить файлы с рабочего стола на кассу, не открывая CashSCP.

        Работа идёт в фоне: окно программы не блокируется, виден прогресс,
        по завершении приходит уведомление.
        """
        session = self._session
        if session is None or not session.is_connected:
            feedback.notify(
                f"{self._ip}: нет подключения, файл не отправлен",
                Level.WARNING,
                parent=self,
            )
            return

        existing = [p for p in local_paths if Path(p).exists()]
        if not existing:
            feedback.notify(
                f"{self._ip}: файлы не найдены", Level.WARNING, parent=self
            )
            return

        dest = self._drop_upload_dir()
        spawn(
            self._upload_to_cash(session, existing, dest),
            label=f"upload:{self._ip}",
        )

    async def _connect_for_transfer(self, ssh) -> object:
        """Отдельное соединение для отправки, с терпимостью к отказам TinyCore.

        SSH-сервер TinyCore не принимает серию новых подключений: следующее
        после успешного может не ответить вовсе. Поэтому ограниченное число
        попыток с паузой. Отказ в пароле не повторяем — пароль здесь уже
        проверен сессией.
        """
        import asyncssh

        from cashcontrol.builtin.file_manager.backends import (
            connect_with_tofu,
            default_known_hosts_path,
        )
        from cashcontrol.core.ssh import SSHConnectionError
        from cashcontrol.infrastructure.config_manager import ConfigManager

        confirm_key = not ConfigManager().settings.connection.ssh_confirm_first_key

        last: Exception | None = None
        for delay in TRANSFER_CONNECT_DELAYS:
            if delay:
                await asyncio.sleep(delay)
            try:
                return await connect_with_tofu(
                    host=self._ip,
                    port=ssh.port,
                    username=ssh.login,
                    password=ssh.successful_password,
                    known_hosts=default_known_hosts_path(),
                    timeout=ssh.timeout,
                    confirm_first_key=confirm_key,
                )
            except (TimeoutError, OSError, asyncssh.Error) as exc:
                last = exc
                logger.warning(
                    "Касса %s не приняла соединение для отправки (%s), повтор",
                    self._ip,
                    type(exc).__name__,
                )
        raise SSHConnectionError(
            f"не удалось подключиться к {self._ip} для отправки: {last}"
        )

    async def _upload_to_cash(self, session, paths: list[str], dest: str) -> None:
        """Отправить файлы на кассу через файловый сервис.

        Соединение здесь отдельное, а не сессионное. На «Тиникоре»
        (TinyCore/dropbear) соединение сессии к этому моменту уже
        исчерпано: сборщики данных открыли под тридцать каналов, после
        чего новые перестают подтверждаться и команда висит до таймаута.
        Плюс встроенный сервис держит постоянный shell-канал и SCP, что на
        таких серверах нельзя смешивать с чужими каналами.

        Транспорт выбирается, потому что SFTP-подсистемы на этих кассах нет.
        """
        import contextlib

        from cashcontrol.builtin.file_manager.backends import build_remote_backend
        from cashcontrol.builtin.file_manager.models import (
            OverwritePolicy,
            TransferOptions,
            TransferResult,
        )
        from cashcontrol.builtin.file_manager.service import RemoteFileService
        ssh = session.ssh
        if getattr(ssh, "_conn", None) is None:
            # Внутри suppress — по той же причине, что и в трёх местах выше:
            # корутина живёт в GUI-потоке (spawn это ensure_future, а не
            # рабочий поток), поэтому полоса доставляется синхронно, и
            # parent=self бросает RuntimeError, если вкладку закрыли через
            # deleteLater() во время выгрузки.
            with contextlib.suppress(RuntimeError):
                feedback.notify(
                    f"{self._ip}: нет подключения к кассе", Level.ERROR, parent=self
                )
            return

        total = len(paths)
        with contextlib.suppress(RuntimeError):
            feedback.notify(
                f"{self._ip}: копирование на кассу — {total} файл(ов) в {dest}",
                Level.INFO,
                parent=self,
            )

        conn = None
        service = None
        try:
            conn = await self._connect_for_transfer(ssh)
            choice = await build_remote_backend(conn, own_connection=True)
            service = RemoteFileService(
                choice.backend, close_backend=choice.close_backend
            )
            result: TransferResult = await service.upload(
                [Path(p) for p in paths],
                dest,
                # Фоновая отправка не может спросить пользователя о конфликте,
                # поэтому переименование вместо перезаписи.
                TransferOptions(overwrite_policy=OverwritePolicy.RENAME),
                on_conflict=None,
            )
        except Exception as exc:
            logger.error("Ошибка отправки на кассу %s: %s", self._ip, exc)
            with contextlib.suppress(RuntimeError):
                feedback.notify(
                    f"{self._ip}: отправка не удалась — {exc}"[:120],
                    Level.ERROR,
                    parent=self,
                )
            return
        finally:
            if service is not None:
                with contextlib.suppress(Exception):
                    await service.close()
            if conn is not None and not conn.is_closed():
                with contextlib.suppress(Exception):
                    conn.close()
                    await conn.wait_closed()

        if result.success:
            audit_log(
                action_type="tool",
                action_name="drop_upload",
                target=self._ip,
                result="success",
                details=f"{result.transferred_files} файл(ов) в {dest}",
            )
            with contextlib.suppress(RuntimeError):
                feedback.notify(
                    f"{self._ip}: отправлено файлов: {result.transferred_files}",
                    Level.SUCCESS,
                    parent=self,
                )
        else:
            with contextlib.suppress(RuntimeError):
                feedback.notify(
                    f"{self._ip}: отправка завершилась с ошибкой",
                    Level.ERROR,
                    parent=self,
                )
