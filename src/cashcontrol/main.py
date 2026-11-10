"""
CashControl — Entry point.

Initializes logging, config, async event loop, and launches the main window.
On first launch, shows setup wizard.
"""

from __future__ import annotations

import asyncio
import contextlib
import sys

import qasync
from PySide6.QtWidgets import QApplication  # must be before qasync

from cashcontrol import __app_name__, __app_user_model_id__, __version__
from cashcontrol.infrastructure.audit_logger import (
    audit_log,
    get_logger,
    setup_logger,
)


def _install_async_exception_handler(loop: asyncio.AbstractEventLoop) -> None:
    """Install a global exception handler for unhandled async exceptions."""
    logger = get_logger()

    def handler(loop: asyncio.AbstractEventLoop, context: dict) -> None:
        exception = context.get("exception")
        message = context.get("message", "")

        if exception:
            # Ignore ConnectionResetError and similar network noise
            if isinstance(exception, (ConnectionResetError, BrokenPipeError)):
                logger.debug(f"Network error (ignored): {exception}")
                return
            logger.error(f"Unhandled async exception: {exception} | {message}")
            audit_log(
                action_type="system",
                action_name="async_error",
                result="failure",
                error_message=str(exception),
            )
        else:
            logger.warning(f"Async warning: {message}")

    loop.set_exception_handler(handler)


def _register_host_key_confirm(window) -> None:
    """Подключить TOFU-диалог ключа хоста к ядру.

    Ядро (core) не импортирует GUI, поэтому подтверждение приходит к нему
    через зарегистрированный async-обработчик. Пока окна нет (wizard,
    ранний старт), обработчика нет — connect() в этот период не вызывается,
    а без окна сработает честный fallback из ``core.hostkey_confirm``.
    """
    from cashcontrol.core import hostkey_confirm
    from cashcontrol.gui import feedback

    async def _confirm(info) -> bool:
        return await feedback.confirm_host_key(info, parent=window)

    hostkey_confirm.set_handler(_confirm)


def main() -> None:
    """Application entry point."""
    setup_logger()
    logger = get_logger()
    audit_log(action_type="system", action_name="app_start", result="success")

    logger.info(f"Starting {__app_name__} v{__version__}")

    # Первичное копирование примеров (commands/collectors/cash_types/detection)
    # из defaults/ — только для отсутствующих файлов, чтобы обновление никогда
    # не затирало то, что пользователь создал или изменил.
    from cashcontrol.infrastructure.seed_defaults import seed_defaults

    seed_defaults()

    from cashcontrol.infrastructure.module_loader import install

    install()  # до любых импортов GUI — иначе excluded-модули не найдутся

    from cashcontrol.infrastructure.pywin32_shim import install as install_shim

    install_shim()  # до qfluentwidgets -> qframelesswindow (import win32api)

    from cashcontrol.infrastructure.config_manager import ConfigManager

    config = ConfigManager()

    # Windows: AppUserModelID связывает ярлык с окном процесса. Без него
    # панель задач берёт иконку у того exe, которым владеет окно, — то есть
    # у pythonw загрузчика, и закреплённая программа показывает питоновскую
    # иконку вместо штатной.
    #
    # Вызывается ДО создания QApplication: идентификатор читается при
    # создании первого окна, и установленный позже уже не подхватывается.
    # Значение обязано совпадать с тем, что инсталлятор пишет в ярлыки,
    # иначе связь снова рвётся — см. CashControl.iss, процедура SetLnkAumid.
    if sys.platform == "win32":
        import ctypes

        with contextlib.suppress(Exception):
            ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID(__app_user_model_id__)

    app = QApplication(sys.argv)
    app.setApplicationName(__app_name__)
    app.setApplicationVersion(__version__)

    from cashcontrol.gui.app_icon import app_icon

    _icon = app_icon()
    if not _icon.isNull():
        app.setWindowIcon(_icon)

    # Setup asyncio event loop — before any dialogs with async
    loop = qasync.QEventLoop(app)
    asyncio.set_event_loop(loop)
    _install_async_exception_handler(loop)

    # Apply theme before any windows
    from cashcontrol.gui.theme_engine import ThemeEngine
    ThemeEngine.instance().apply(config.settings.general.theme)

    # Show main window (after wizard if first launch)
    def _show_main_window():
        from cashcontrol.gui.main_window import MainWindow
        global _main_window          # держим ссылку — иначе GC удалит окно
        _main_window = MainWindow()
        _main_window.show()
        _register_host_key_confirm(_main_window)
        return _main_window

    # First launch — run setup wizard (after event loop starts)
    if config.is_first_launch:
        logger.info("First launch detected, showing setup wizard")
        from cashcontrol.gui.dialogs.setup_wizard import CashControlSetupWizard

        wizard = CashControlSetupWizard(config)
        from PySide6.QtCore import QTimer

        def _run_wizard():
            result = wizard.exec()
            if not result:
                logger.info("Setup wizard cancelled, exiting")
                sys.exit(0)
            window = _show_main_window()
            # Предупреждения мастер копит, а не показывает: сигнал finished
            # приходит после того, как Qt скрыл диалог, и полоса с его
            # родителем ушла бы в дочерний виджет невидимого окна. Показываем
            # их у главного окна, родителем которого переживает и панель
            # журнала: на момент вызова и то, и другое уже на экране.
            warning = wizard.take_warnings()
            if warning:
                from cashcontrol.gui import feedback
                from cashcontrol.gui.notification_manager import Level

                feedback.notify(
                    warning, Level.WARNING, title="Внимание", parent=window
                )

        QTimer.singleShot(0, _run_wizard)
    else:
        _show_main_window()

    logger.info("Entering event loop")

    with loop:
        try:
            loop.run_forever()
        except KeyboardInterrupt:
            logger.info("Keyboard interrupt received")
        finally:
            logger.info("Event loop exited")
            audit_log(action_type="system", action_name="app_exit", result="success")


if __name__ == "__main__":
    main()
