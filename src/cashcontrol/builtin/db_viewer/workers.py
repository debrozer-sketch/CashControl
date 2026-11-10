"""CashControl DB viewer: workers."""
from __future__ import annotations

import contextlib

import psycopg2
from PySide6.QtCore import QThread, Signal

from cashcontrol.builtin.db_viewer.formatting import _human
from cashcontrol.builtin.db_viewer.storage import _DbError

# Сервер снимает запрос, работающий дольше этого лимита (миллисекунды).
# Без него зависший SELECT жил бы вечно: воркер нельзя прервать посреди
# cur.execute(), и единственным средством был terminate() потока.
STATEMENT_TIMEOUT_MS = 120_000

# Часовой пояс сессии. timestamptz иначе читается и пишется в разных зонах:
# на экране — локальная зона ПК, при сохранении naive-значение трактует
# сервер по зоне сессии, и момент времени молча сдвигается. UTC фиксирует
# обе стороны (см. _fmt и _parse_value в formatting.py).
SESSION_TIMEZONE = 'UTC'


class _ConnFactory:  # Соединение psycopg2; пароли перебираются до первого успеха.

    def __init__(self, host, port, user, passwords, database):
        self.host, self.port, self.user = host, int(port), user
        self.passwords = list(passwords or [])
        self.database = database or 'postgres'

    def connect(self, database=None):
        db = database or self.database
        last = None
        for pw in self.passwords:
            try:
                conn = psycopg2.connect(
                    host=self.host, port=self.port,
                    user=self.user, password=pw, dbname=db,
                    connect_timeout=5,
                    application_name='CashControl',
                    client_encoding='UTF8',
                    # statement_timeout спасает от вечного SELECT,
                    # TimeZone — от сдвига timestamptz при сохранении.
                    options=f'-c statement_timeout={STATEMENT_TIMEOUT_MS} '
                            f'-c TimeZone={SESSION_TIMEZONE}')
                with contextlib.suppress(Exception):
                    conn.autocommit = False
                return conn
            except psycopg2.Error as e:
                last = e
                if getattr(e, 'pgcode', None) != '28P01':
                    # 28P01 — неверный пароль, есть смысл пробовать следующий.
                    # Любая другая ошибка (сеть, отсутствие базы, права)
                    # воспроизводится со всеми паролями: перебор просто
                    # умножал паузу на N паролей.
                    break
        raise _DbError(f'Нет соединения с {self.user}@{self.host}:{self.port}/{db}: '
                       + (_human(last) if last else 'нет паролей'))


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
                    conn.close()

    def cancel(self, wait_ms=1500):
        self.requestInterruption()
        if self.isRunning():
            # conn.cancel() асинхронно снимает текущий запрос: сервер шлёт
            # ошибку, поток сам выходит через finally и закрывает соединение.
            # terminate() рвал поток посреди чего угодно — finally не
            # выполнялся, соединение с открытой транзакцией оставалось
            # висеть на кассе, а при записи в БД батч обрывался без rollback.
            conn = self._conn
            if conn is not None:
                with contextlib.suppress(Exception):
                    conn.cancel()
        self.wait(wait_ms)


# # Каталог-запросы (портированы из pgweb/pkg/statements/sql/*.sql)
