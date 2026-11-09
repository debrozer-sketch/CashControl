"""Миксин управления VNC-виджетом вкладки кассы.

Тонкая обвязка вокруг EmbeddedVNCWidget: публичные вызовы, реакция на
падение ping и восстановление VNC после переподключения SSH.
"""

from __future__ import annotations

import logging
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from cashcontrol.gui.cash_session_widget import CashSessionWidget

    _Base = CashSessionWidget
else:
    _Base = object

logger = logging.getLogger("cashcontrol.gui.cash_session_widget")


class VncControlsMixin(_Base):
    """Методы управления VNC; всё состояние живёт в CashSessionWidget."""

    # ── Public VNC API ───────────────────────────────────────────────────

    def connect_vnc(self) -> None:
        """Connect embedded VNC (called from keyboard shortcut)."""
        self._vnc_widget.connect_vnc()

    def set_vnc_process_sink(self, sink) -> None:
        """Передать внешнему VNC-клиенту приёмник процесса (см. SessionManager)."""
        self._vnc_widget.set_process_sink(sink)
    def watch_ping(self, on_ping) -> None:
        """Подписаться на статус пинга, чтобы поднимать VNC после обрыва.

        SessionManager шлёт ping_status_changed для всех хостов, поэтому
        отфильтровываем по своему адресу.
        """

        def _handler(ip: str, status: str) -> None:
            if ip == self._ip:
                self._on_ping_status(status)

        on_ping.connect(_handler)

    def _on_ping_status(self, status: str) -> None:
        """Обрыв и восстановление связи с кассой.

        Раньше автопереподключения не было вовсе: SessionManager только
        обновлял точку на вкладке. Если в момент обрыва был открыт VNC, он
        оставался с мёртвой картинкой, а поднять его заново можно было
        только закрытием вкладки или сменой IP.
        """
        reachable = status in ("ok", "slow")

        if not reachable:
            if not self._ssh_was_down and self._vnc_was_open:
                logger.info("[VNC] SSH недоступен, VNC будет восстановлен")
            self._ssh_was_down = True
            return

        if not self._ssh_was_down:
            return
        self._ssh_was_down = False

        if not self._vnc_was_open:
            return
        if self._session is not None and self._session.is_connected:
            logger.info("[VNC] SSH восстановлен, переподключаю VNC")
            self._vnc_resume = True
            self._vnc_widget.connect_vnc()
            return

        logger.info("[VNC] SSH восстановлен, переподключаю сессию и VNC")
        self._vnc_resume = True
        self.start_connecting()

    def disconnect_vnc(self) -> None:
        """Явное отключение: сбрасывает намерение, автовосстановления не будет."""
        self._vnc_was_open = False
        self._vnc_resume = False
        self._vnc_widget.disconnect_vnc()

    def open_vnc_client(self, fullscreen: bool) -> None:
        """Open VNC via the available client (external exe or built-in viewer)."""
        logger.info("[VNC] open client for %s", self._ip)
        self._vnc_widget.open_client(fullscreen)

    def open_vnc_external(self) -> None:
        logger.info(f"[VNC] open_vnc_external called for {self._ip}")
        from cashcontrol.infrastructure.config_manager import ConfigManager
        builtin = ConfigManager().settings.builtin
        self._vnc_widget.open_client(
            fullscreen=builtin.vnc_start_mode == "fullscreen"
        )
