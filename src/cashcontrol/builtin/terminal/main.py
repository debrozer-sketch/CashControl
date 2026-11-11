"""Точка входа вендоренного терминала: qasync-цикл + главное окно.

Терминал запускается ОТДЕЛЬНЫМ процессом (см. ssh_terminal_launcher.py):
собственный QApplication и event loop, потому что в общем цикле CashControl
он тормозил и тормозил приложение. Опциональные аргументы --host/--port/
--login/--password-stdin задают авто-подключение к кассе при старте.
Пароль передаётся первой строкой stdin (не в argv), чтобы не светиться
в списке процессов.
"""

from __future__ import annotations

import argparse
import asyncio
import logging
import os
import sys
from datetime import date, timedelta
from logging.handlers import RotatingFileHandler
from pathlib import Path

import qasync
from PySide6.QtGui import QIcon
from PySide6.QtWidgets import QApplication

_RUNTIME_ROOT = Path(__file__).resolve().parent
if str(_RUNTIME_ROOT) not in sys.path:
    sys.path.insert(0, str(_RUNTIME_ROOT))

# Шим pywin32 до любых импортов qfluentwidgets -> qframelesswindow
# (его win32_utils ждёт модуль win32api; в dist pywin32 снят, реальную
# реализацию даёт cashcontrol.infrastructure.pywin32_shim).
# Шим pywin32 до любых импортов qfluentwidgets -> qframelesswindow
# (его win32_utils ждёт модуль win32api; в dist pywin32 снят, реальную
# реализацию даёт cashcontrol.infrastructure.pywin32_shim).
# terminal/main.py -> _RUNTIME_ROOT=builtin/terminal; три уровня вверх —
# корень пакета-обёртки (dev: src/, dist: runtime/app/).
_app_root = _RUNTIME_ROOT.parent.parent.parent
if (_app_root / "cashcontrol" / "infrastructure" / "pywin32_shim.py").is_file():
    if str(_app_root) not in sys.path:
        sys.path.insert(0, str(_app_root))
    from cashcontrol.infrastructure.pywin32_shim import install

    install()

from ui.main_window import MainWindow  # noqa: E402 — путь собирается выше

_LOG = logging.getLogger("ssh_term.main")

_FMT = "%(asctime)s %(name)s %(levelname)s: %(message)s"
_DATEFMT = "%H:%M:%S"


def _setup_logging() -> str | None:
    """Настроить лог: консоль (dev) или файл logs/ssh_terminal_<дата>.log.

    Под pythonw (нет консоли) logging.basicConfig пишет в DEVNULL — падение
    входа в терминал. Возвращает путь к файлу лога либо None (консоль).
    """
    root = logging.getLogger()
    tty = sys.stdout is not None and bool(getattr(sys.stdout, "isatty", lambda: False)())
    if tty:
        logging.basicConfig(level=logging.INFO, format=_FMT, datefmt=_DATEFMT)
        logging.getLogger("asyncssh").setLevel(logging.WARNING)
        return None
    log_dir = Path(__file__).resolve().parent / "logs"
    log_dir.mkdir(parents=True, exist_ok=True)
    # pid в имени: терминалов может быть несколько одновременно, а
    # RotatingFileHandler не синхронизирован между процессами — общий файл
    # давал конфликт rollover (Windows запрещает rename открытого файла).
    path = log_dir / f"ssh_terminal_{date.today().isoformat()}_{os.getpid()}.log"
    handler = RotatingFileHandler(
        path, maxBytes=5 * 1024 * 1024, backupCount=1, encoding="utf-8",
    )
    handler.setFormatter(logging.Formatter(_FMT, _DATEFMT))
    root.addHandler(handler)
    root.setLevel(logging.INFO)
    logging.getLogger("asyncssh").setLevel(logging.WARNING)
    _prune_old_terminal_logs(log_dir)
    return str(path)


def _prune_old_terminal_logs(log_dir: Path) -> None:
    """Удалить логи терминала старше месяца (процесс короткоживущий).

    Имя: ssh_terminal_YYYY-MM-DD_<pid>.log(.1) — дата в позиции 13:23.
    """
    try:
        cutoff = date.today() - timedelta(days=30)
        for path in log_dir.glob("ssh_terminal_*.log*"):
            try:
                file_date = date.fromisoformat(path.name[13:23])
            except ValueError:
                continue
            if file_date < cutoff:
                path.unlink(missing_ok=True)
    except OSError:
        pass


def _read_password_from_stdin() -> str | None:
    """Первая строка stdin = пароль (показывается в процессе как pipe)."""
    if sys.stdin is None:
        return None
    line = sys.stdin.readline()
    if not line:
        return None
    return line.rstrip("\r\n")


def _app_icon() -> QIcon:
    """Основная иконка CashControl: ищется в корне сборки или проекта.

    Терминал — отдельный процесс и не импортирует cashcontrol, поэтому
    корень определяется по расположению интерпретатора и этого модуля.
    """
    candidates: list[Path] = [Path(sys.executable).parent.parent]
    candidates.extend(Path(__file__).resolve().parents[:6])
    for base in candidates:
        for rel in ("icon.ico", "src/cashcontrol/gui/resources/icon.ico"):
            candidate = base / rel
            if candidate.is_file():
                return QIcon(str(candidate))
    return QIcon()


def main() -> int:
    parser = argparse.ArgumentParser(
        prog="ssh_terminal",
        description="CashControl built-in SSH terminal (standalone process)",
    )
    parser.add_argument("--host", help="auto-connect SSH host")
    parser.add_argument("--port", type=int, default=22, help="SSH port")
    parser.add_argument("--login", help="SSH username")
    parser.add_argument("--name", help="profile/tab name")
    parser.add_argument(
        "--password-stdin",
        action="store_true",
        help="read password from the first stdin line (hidden from process list)",
    )
    args = parser.parse_args()

    log_path = _setup_logging()
    if log_path:
        _LOG.info("logging to %s", log_path)

    password = None
    if args.password_stdin:
        password = _read_password_from_stdin()
        _LOG.info("password via stdin: %s", "received" if password is not None else "empty")

    app = QApplication(sys.argv)
    app.setApplicationName("SshTerminal")
    app.setOrganizationName("SshTerminalPrototype")
    app.setWindowIcon(_app_icon())

    loop = qasync.QEventLoop(app)
    asyncio_loop = qasync.get_event_loop() if hasattr(qasync, "get_event_loop") else loop
    # qasync.QEventLoop() не делает asyncio.set_event_loop(self): без этого
    # ensure_future в session.start() планируется в голом ProactorEventLoop,
    # который никогда не запускается -> "зависшее подключение" без единого лога.
    asyncio.set_event_loop(asyncio_loop)
    with asyncio_loop:
        window = MainWindow()

        # TOFU-диалог в child: тот же виджет подтверждения, что и в
        # основном приложении. Родитель обязателен: confirm_host_key с
        # parent=None возвращает False, не показывая диалог (врата ядра
        # отклонили бы первое подключение молча).
        from cashcontrol.core import hostkey_confirm
        from cashcontrol.gui.feedback import confirm_host_key

        async def _confirm(info) -> bool:
            return await confirm_host_key(info, parent=window)

        hostkey_confirm.set_handler(_confirm)

        window.show()
        if args.host:
            from data.profiles import HostProfile

            profile = HostProfile(
                name=args.name or f"{args.login}@{args.host}",
                host=args.host,
                username=args.login,
                port=args.port,
                password=password,
            )
            window.new_connection(profile)
            _LOG.info("auto-connect started for %s:%s as %s", args.host, args.port, args.login)
        asyncio_loop.run_forever()

    return 0


if __name__ == "__main__":
    sys.exit(main())
