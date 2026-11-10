"""
Main window — application main window.

Layout:
  - Left: narrow icon sidebar (settings, tools)
  - Right: tab bar + toolbar + content
"""

from __future__ import annotations

from PySide6.QtCore import QKeyCombination, QSettings, QSize, Qt, QTimer
from PySide6.QtGui import QCloseEvent, QKeySequence, QShortcut
from PySide6.QtWidgets import (
    QApplication,
    QFrame,
    QHBoxLayout,
    QMainWindow,
    QVBoxLayout,
    QWidget,
)

from cashcontrol import __app_name__, __version__
from cashcontrol.actions_registry import ActionsRegistry
from cashcontrol.gui.sidebar import SidebarPanel
from cashcontrol.gui.status_bar import CashStatusBar
from cashcontrol.gui.tab_manager import TabManager
from cashcontrol.infrastructure.audit_logger import audit_log, get_logger

logger = get_logger()


class MainWindow(QMainWindow):
    """Top-level application window with sidebar + tabbed content."""

    _SETTINGS_GROUP = "MainWindow"

    def __init__(self) -> None:
        super().__init__()

        self.setWindowTitle(f"{__app_name__} v{__version__}")
        self.setMinimumSize(QSize(960, 640))

        from cashcontrol.gui.app_icon import apply_window_icon
        apply_window_icon(self)
        self.setObjectName("CashControlMainWindow")

        self._registry = ActionsRegistry()
        self._shutting_down = False

        self._init_ui()
        self._restore_geometry()

        self.set_status("Готово")
        audit_log(action_type="system", action_name="app_start", result="success")

    @property
    def registry(self) -> ActionsRegistry:
        return self._registry

    def _init_ui(self) -> None:
        central = QWidget(self)
        self.setCentralWidget(central)

        root_layout = QHBoxLayout(central)
        root_layout.setContentsMargins(0, 0, 0, 0)
        root_layout.setSpacing(0)

        # Sidebar
        self._sidebar = SidebarPanel(self)
        root_layout.addWidget(self._sidebar)

        sep_box = QWidget(central)
        sep_lay = QVBoxLayout(sep_box)
        sep_lay.setContentsMargins(0, 8, 0, 8)
        sep_lay.setSpacing(0)
        separator = QFrame(sep_box)
        separator.setFrameShape(QFrame.Shape.VLine)
        separator.setFrameShadow(QFrame.Shadow.Sunken)
        separator.setFixedWidth(1)
        from cashcontrol.gui.theme_helper import color as _tc
        separator.setStyleSheet(f"background-color: {_tc('separator')};")
        sep_lay.addWidget(separator)
        root_layout.addWidget(sep_box)

        # Right panel
        right_panel = QWidget(central)
        right_layout = QVBoxLayout(right_panel)
        right_layout.setContentsMargins(4, 4, 4, 4)
        right_layout.setSpacing(2)

        self._tab_manager = TabManager(self)
        self._tab_manager.active_tab_changed.connect(self._on_tab_changed)
        # Стили вкладок задаёт ThemeEngine через токены палитры: свой
        # stylesheet на виджете перебивал бы общий QSS и оставлял панель
        # светлой в тёмной теме.
        right_layout.addWidget(self._tab_manager, stretch=1)

        # Ctrl+T — быстрое добавление новой кассы
        sc_new_tab = QShortcut(QKeySequence(QKeyCombination(Qt.ControlModifier, Qt.Key_T)), self)
        sc_new_tab.setContext(Qt.ShortcutContext.WindowShortcut)
        sc_new_tab.activated.connect(self._tab_manager.open_add_tab_dialog)

        # Горячие клавиши быстрого запуска инструментов.
        # QKeySequence привязывается по коду клавиши — работает на любой раскладке.
        toolbar_hotkeys = {
            QKeySequence(QKeyCombination(Qt.ControlModifier, Qt.Key_S)): "_on_ssh",
            QKeySequence(QKeyCombination(Qt.ControlModifier, Qt.Key_W)): "_on_winscp",
            QKeySequence(QKeyCombination(Qt.ControlModifier, Qt.Key_D)): "_on_postgres",
            QKeySequence(QKeyCombination(Qt.ControlModifier, Qt.Key_R)): "_on_restart_pos",
            QKeySequence(QKeyCombination(Qt.ControlModifier | Qt.ShiftModifier, Qt.Key_R)): "_on_reboot_terminal",
            QKeySequence(Qt.Key_F5): "_on_refresh_info",
            QKeySequence(Qt.Key_F6): "_on_postgres",
            QKeySequence(Qt.Key_F7): "_on_keyboard",
            QKeySequence(Qt.Key_F8): "_on_commands_clicked",
        }
        for seq, handler in toolbar_hotkeys.items():
            sc = QShortcut(QKeySequence(seq), self)
            sc.setContext(Qt.ShortcutContext.WindowShortcut)
            sc.activated.connect(getattr(self._tab_manager.cash_toolbar, handler))

        sc_vnc = QShortcut(QKeySequence(QKeyCombination(Qt.ControlModifier, Qt.Key_V)), self)
        sc_vnc.setContext(Qt.ShortcutContext.WindowShortcut)
        sc_vnc.activated.connect(self._hotkey_vnc_embedded)
        sc_vnc_ext = QShortcut(QKeySequence(QKeyCombination(Qt.ControlModifier | Qt.ShiftModifier, Qt.Key_V)), self)
        sc_vnc_ext.setContext(Qt.ShortcutContext.WindowShortcut)
        sc_vnc_ext.activated.connect(self._hotkey_vnc_external)

        # Зажатый Ctrl показывает строку-шпаргалку под панелью инструментов:
        # одна строка со всеми хоткеями вместо бейджей поверх кнопок.
        from cashcontrol.gui.hotkey_hints import HotkeyHintController, HotkeyHintLegend

        self._hotkey_hints = HotkeyHintController(QApplication.instance(), self)
        self._hotkey_legend = HotkeyHintLegend(self)
        self._hotkey_hints.hints_toggled.connect(self._toggle_hotkey_legend)
        from cashcontrol.gui.theme_engine import ThemeEngine

        self._hotkey_legend_theme_signal = ThemeEngine.instance().theme_changed
        self._hotkey_legend_theme_signal.connect(self._hotkey_legend._refresh_theme)

        self._status_bar = CashStatusBar(self)
        right_layout.addWidget(self._status_bar)

        root_layout.addWidget(right_panel, stretch=1)

        # Connect status bar to session and notification signals
        from cashcontrol.gui.history_manager import get_history_manager
        from cashcontrol.gui.notification_manager import get_notification_manager
        self._tab_manager.active_tab_changed.connect(self._status_bar.set_active_ip)
        get_history_manager().entry_added.connect(self._status_bar.add_history_entry)
        get_notification_manager().notification_added.connect(
            self._status_bar.add_notification
        )

    def showEvent(self, event) -> None:
        super().showEvent(event)
        if not getattr(self, "_post_show_done", False):
            self._post_show_done = True
            # Отложенная инициализация: окно уже показано, тяжёлое грузим в фоне
            QTimer.singleShot(0, self._post_show_init)
            # Восстановление вкладок тоже одноразовое: повторный показ/смена темы
            # не должны приводить к дублирующему подключению касс.
            QTimer.singleShot(0, self._tab_manager.restore_sessions)

    def _post_show_init(self) -> None:
        """Deferred init after the window is visible (acceleration step 5)."""
        import time as _time

        t0 = _time.perf_counter()
        try:
            self._registry.ensure_loaded()
        except Exception:
            logger.exception("Post-show init: failed to load commands")
        dt_ms = (_time.perf_counter() - t0) * 1000
        logger.debug(f"Post-show init completed in {dt_ms:.1f} ms")

    def _toggle_hotkey_legend(self, on: bool, _shift: bool) -> None:
        toolbar = self._tab_manager.cash_toolbar
        if on:
            self._hotkey_legend.show_under(toolbar)
        else:
            self._hotkey_legend.hide()

    def _on_tab_changed(self, ip: object) -> None:
        """Update status when active tab changes."""
        if ip:
            self.set_status(f"Активная касса: {ip}")
        else:
            self.set_status("Готово")

    # ── VNC hotkeys ──────────────────────────────────────────────────────

    def _active_session_widget(self):
        return self._tab_manager.get_active_session()

    def _hotkey_vnc_embedded(self) -> None:
        """Ctrl+V — подключить встроенный VNC-просмотр активной кассы."""
        sw = self._active_session_widget()
        if sw is None:
            self.set_status("Нет активной вкладки кассы")
            return
        sw.connect_vnc()

    def _hotkey_vnc_external(self) -> None:
        """Ctrl+Shift+V — открыть доступный VNC-клиент (внешний или свой
        просмотрщик в отдельном окне) для активной кассы."""
        sw = self._active_session_widget()
        if sw is None:
            self.set_status("Нет активной вкладки кассы")
            return
        sw.open_vnc_external()

    def _restore_geometry(self) -> None:
        settings = QSettings(__app_name__, __app_name__)
        settings.beginGroup(self._SETTINGS_GROUP)
        geometry = settings.value("geometry")
        if geometry is not None:
            self.restoreGeometry(geometry)
        settings.endGroup()

    def closeEvent(self, event: QCloseEvent) -> None:
        """Закрытие приложения через асинхронный shutdown.

        Синхронный closeEvent не может ждать мёртвые каналы, поэтому
        тяжёлая очистка (SSH/DB/задачи/VNC) уходит в фоновую корутину с
        ограниченным таймаутом, а выход из приложения происходит после
        неё. Повторный closeEvent (пользователь жмёт закрыть ещё раз,
        пока идёт очистка) — no-op.
        """
        if self._shutting_down:
            event.accept()
            return
        self._shutting_down = True

        settings = QSettings(__app_name__, __app_name__)
        settings.beginGroup(self._SETTINGS_GROUP)
        settings.setValue("geometry", self.saveGeometry())
        settings.endGroup()
        self._tab_manager.save_sessions()
        event.accept()
        self.hide()

        import asyncio

        from PySide6.QtWidgets import QApplication

        from cashcontrol.infrastructure.task_runner import spawn

        async def _final_shutdown() -> None:
            try:
                await asyncio.wait_for(
                    self._tab_manager.shutdown(), timeout=10.0
                )
            except Exception as exc:
                # Очистка не должна застревать между пользователем и
                # выходом, но причина обязана попасть в журнал
                logger.error(f"Ошибка завершающего shutdown приложения: {exc}")
            finally:
                logger.info("Shutdown приложения завершён, выход")
                QApplication.quit()

        spawn(_final_shutdown(), label="app-shutdown")

    def set_status(self, text: str) -> None:
        self._status_bar.set_status_text(text)

    @property
    def tab_manager(self) -> TabManager:
        return self._tab_manager
