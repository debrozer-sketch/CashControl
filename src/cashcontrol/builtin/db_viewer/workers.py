"""CashControl DB viewer: workers."""
from __future__ import annotations

import contextlib

from PySide6.QtCore import QThread, Signal

from cashcontrol.builtin.db_viewer.formatting import _human
from cashcontrol.builtin.db_viewer.storage import _DbError

# Сервер снимает запрос, работающий дольше этого лимита (миллисекунды).
# Без него зависший SELECT жил бы вечно: воркер нельзя прервать посреди
# execute, и единственным средством был terminate() потока.
# Kernel-сессия гасит запрос CancelRequest'ом, соединение живёт.
STATEMENT_TIMEOUT_MS = 120_000

# Часовой пояс сессии. timestamptz иначе читается и пишется в разных зонах:
# на экране — локальная зона ПК, при сохранении naive-значение трактует
# сервер по зоне сессии, и момент времени молча сдвигается. UTC фиксирует
# обе стороны (см. _fmt и _parse_value в formatting.py).
SESSION_TIMEZONE = 'UTC'


class _ConnFactory:  # Соединение ядра (cashcore.DbSession); пароли перебираются до первого успеха.

    def __init__(self, host, port, user, passwords, database):
        self.host, self.port, self.user = host, int(port), user
        self.passwords = list(passwords or [])
        self.database = database or 'postgres'

    def connect(self, database=None):
        db = database or self.database
        conn = self._kernel(db)
        try:
            conn.connect(self.passwords)
        except Exception as e:
            conn.disconnect()
            raise _DbError(f'Нет соединения с {self.user}@{self.host}:{self.port}/{db}: '
                           + _human(e)) from e
        try:
            # TimeZone/UTC — паритет options psycopg2-версии: timestamptz
            # читается и пишется в одной зоне (см. SESSION_TIMEZONE).
            conn.batch_execute(f"SET TimeZone='{SESSION_TIMEZONE}'")
        except Exception as e:
            conn.disconnect()
            raise _DbError(f'Нет соединения с {self.user}@{self.host}:{self.port}/{db}: '
                           + _human(e)) from e
        return conn

    def _kernel(self, db):
        from cashcontrol.core.native import cashcore

        return cashcore.DbSession(
            self.host, self.port, self.user, db,
            connect_timeout_s=5.0,
            query_timeout_s=STATEMENT_TIMEOUT_MS / 1000.0)


class _Worker(QThread):  # Выполняет fn(conn, worker) в отдельном потоке; отменяем при закрытии.
    done = Signal(object)
    failed = Signal(str)

    def __init__(self, factory, fn, database=None, parent=None):
        super().__init__(parent)
        self._factory, self._fn, self._database = factory, fn, database
        self._conn = None

    def run(self):
        conn = None
        try:
            conn = self._factory.connect(self._database)
            self._conn = conn
            res = self._fn(conn, self)
            if not self.isInterruptionRequested():
                self.done.emit(res)
        except Exception as e:
            if not self.isInterruptionRequested():
                self.failed.emit(_human(e))
        finally:
            self._conn = None
            if conn is not None:
                with contextlib.suppress(Exception):
                    conn.disconnect()

    def cancel(self, wait_ms=1500):
        self.requestInterruption()
        if self.isRunning():
            # cancel() гасит текущий запрос CancelRequest'ом: сервер шлёт
            # ошибку, поток сам выходит через finally и закрывает
            # соединение. terminate() рвал поток посреди чего угодно —
            # finally не выполнялся, соединение с открытой транзакцией
            # оставалось висеть на кассе, а при записи в БД батч обрывался
            # без rollback.
            conn = self._conn
            if conn is not None:
                with contextlib.suppress(Exception):
                    conn.cancel()
        self.wait(wait_ms)


# # Каталог-запросы (портированы из pgweb/pkg/statements/sql/*.sql)
