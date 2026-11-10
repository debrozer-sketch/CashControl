"""CashControl DB viewer: tables_panel."""
from __future__ import annotations

import html
from typing import ClassVar

from PySide6.QtCore import QSize, Qt, QTimer, Signal
from PySide6.QtGui import QBrush, QColor
from PySide6.QtWidgets import (
    QHBoxLayout,
    QLabel,
    QListWidget,
    QListWidgetItem,
    QMenu,
    QVBoxLayout,
    QWidget,
)
from qfluentwidgets import (
    BodyLabel,
    ComboBox,
    SearchLineEdit,
)

from cashcontrol.builtin.db_viewer.formatting import _qtable
from cashcontrol.builtin.db_viewer.sql import _SQL_TABLES
from cashcontrol.builtin.db_viewer.storage import _DbError, _icon
from cashcontrol.builtin.db_viewer.workers import _Worker
from cashcontrol.gui import feedback
from cashcontrol.gui.notification_manager import Level
from cashcontrol.gui.theme_helper import color as _tc
from cashcontrol.gui.theme_helper import font_size


class _TablesPanel(QWidget):
    openTable = Signal(str, str, str)   # database, schema, table

    # Иконка таблицы: DICTIONARY с горизонтальными строками читается как
    # сетка данных. TILES (плитки) и VIEW не прижились по отзыву, GRID во
    # FluentIcon не существует (раньше был листок-заглушка).
    _KIND_ICON: ClassVar[dict[str, str]] = {'r': 'DICTIONARY', 'p': 'DICTIONARY'}

    def __init__(self, factory, parent=None):
        super().__init__(parent)
        self._factory = factory
        self._database = factory.database
        self._schema = 'public'
        self._tables = []               # (name, kind)
        self._worker = None
        self._info_seq = 0
        self._workers: set[_Worker] = set()
        lay = QVBoxLayout(self)
        lay.setContentsMargins(10, 10, 6, 10)
        lay.setSpacing(8)
        # Полоса базы как в pgweb (current-database): тонированная подложка,
        # иконка БД слева, имя базы рядом. Подпись «База данных» не нужна —
        # имя читается в самой полосе.
        strip = QWidget(self)
        strip_lay = QHBoxLayout(strip)
        strip_lay.setContentsMargins(8, 4, 8, 4)
        strip_lay.setSpacing(6)
        db_icon = QLabel(strip)
        db_icon.setPixmap(_icon('LIBRARY').pixmap(16, 16))
        db_icon.setFixedSize(16, 16)
        db_icon.setStyleSheet('background: transparent; border: none;')
        strip_lay.addWidget(db_icon)
        self._db_combo = ComboBox(strip)
        self._db_combo.currentTextChanged.connect(self._on_db)
        strip_lay.addWidget(self._db_combo, 1)
        strip.setStyleSheet(
            f'background: {_tc("bg_tertiary")}; border-radius: 6px;')
        lay.addWidget(strip)
        self._search = SearchLineEdit(self)
        self._search.setPlaceholderText('Поиск таблиц…')
        self._search.setClearButtonEnabled(True)
        self._search.textChanged.connect(self._apply_search)
        lay.addWidget(self._search)
        self._list = QListWidget(self)
        self._list.setIconSize(QSize(16, 16))
        self._list.setTextElideMode(Qt.ElideRight)
        self._list.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self._list.setUniformItemSizes(False)
        self._list.setSpacing(1)
        self._list.setStyleSheet(
            'QListWidget { background: transparent; border: none; padding: 0; }'
            'QListWidget::item { padding: 6px 8px; border-radius: 4px; }')
        self._list.itemDoubleClicked.connect(self._on_activate)
        self._list.itemClicked.connect(self._on_click)
        self._list.setContextMenuPolicy(Qt.CustomContextMenu)
        self._list.customContextMenuRequested.connect(self._menu)
        lay.addWidget(self._list, 1)

        lay.addWidget(self._caption('О таблице', self))
        self._info = QLabel('выберите таблицу', self)
        self._info.setWordWrap(True)
        self._info.setTextFormat(Qt.RichText)
        self._info.setFixedHeight(96)
        self._info.setAlignment(Qt.AlignTop | Qt.AlignLeft)
        self._info.setStyleSheet(
            f'color: {_tc("text_secondary")}; font-size: {font_size("hint")}px;'
            'background: transparent; border: none;')
        lay.addWidget(self._info)
        # отложенная загрузка свойств: не спамим подключениями при пробеге по списку
        self._info_worker = None
        self._info_target = None
        self._info_timer = QTimer(self)
        self._info_timer.setSingleShot(True)
        self._info_timer.setInterval(220)
        self._info_timer.timeout.connect(self._load_info)

    @staticmethod
    def _caption(text, parent):
        """Подпись раздела вместо рамки вокруг него."""
        lbl = BodyLabel(text, parent)
        lbl.setStyleSheet(
            f'color: {_tc("text_secondary")}; font-size: {font_size("micro")}px;')
        return lbl
    def set_databases(self, dbs):
        self._db_combo.blockSignals(True)
        self._db_combo.clear()
        self._db_combo.addItems(dbs)
        if self._database in dbs:
            self._db_combo.setCurrentText(self._database)
        self._db_combo.blockSignals(False)
        self._load_tables()

    def _on_db(self, db):
        if db:
            self._database = db
            self._load_tables()

    def _load_tables(self):
        schema = self._schema

        def job(conn, worker):
            cur = conn.cursor()
            cur.execute(_SQL_TABLES, (schema,))
            return [(r[0], r[1]) for r in cur.fetchall()]

        def on_done(items):
            self._tables = items
            self._apply_search()
        w = _Worker(self._factory, job, database=self._database, parent=self)
        w.done.connect(on_done)
        w.failed.connect(
            lambda m: feedback.notify(m, Level.ERROR, parent=self))
        self._worker = w
        self._track(w)
        w.start()

    def _track(self, w) -> None:
        """Взять воркер под учёт: он дочерний QObject и переживёт панель."""
        self._workers.add(w)
        w.finished.connect(lambda w=w: self._workers.discard(w))

    def _apply_search(self):
        """Список таблиц с заголовком-счётчиком.

        Представления и мат. представления в списке не показываются:
        оператор кассы работает с данными, а не со схемой, и виды только
        засоряли список (отзыв после первого pgweb-варианта).
        """
        q = self._search.text().strip().lower()
        self._list.clear()
        names = sorted(name for name, kind in self._tables
                       if kind in ('r', 'p')
                       and (not q or q in name.lower()))
        if names:
            self._list.addItem(self._separator(f'Таблицы · {len(names)}'))
            for name in names:
                kind = next(k for n, k in self._tables if n == name)
                it = QListWidgetItem(
                    _icon(self._KIND_ICON.get(kind, 'DICTIONARY')), name)
                it.setToolTip(f'{self._schema}.{name} · '
                              f'{_KIND_LABEL_C.get(kind, kind)}')
                it.setData(Qt.UserRole, (name, kind))
                self._list.addItem(it)
        else:
            self._list.addItem(self._separator('ничего не найдено'))

    @staticmethod
    def _separator(text):
        """Заголовок группы: некликабельная строка без иконки."""
        it = QListWidgetItem(text)
        it.setFlags(Qt.NoItemFlags)
        it.setForeground(QBrush(QColor(_tc('text_secondary'))))
        font = it.font()
        font.setBold(True)
        it.setFont(font)
        return it

    def _on_click(self, it):
        data = it.data(Qt.UserRole)
        if data is None:
            return  # заголовок группы
        name, kind = data
        # мгновенный лёгкий отклик без обращения к БД; имена экранируются:
        # _info — RichText, а имя таблицы или комментария из метаданных не
        # обязано быть безопасным HTML
        self._info_target = (name, kind)
        kind_s = _KIND_LABEL_C.get(kind, kind)
        self._info.setText(
            f'<b>{html.escape(f"{self._schema}.{name}")}</b> '
            f'<span style="color:gray">({html.escape(kind_s)})</span><br>'
            f'<i>Загрузка…</i>')
        self._info_timer.start()  # дебаунс 220 мс

    def _load_info(self):
        """Свойства таблицы: строки/колонки/размер (асинхронно)."""
        esc = html.escape
        if not self._info_target:
            return
        name, kind = self._info_target
        self._info_seq += 1
        seq = self._info_seq
        schema = self._schema

        def job(conn, worker):
            cur = conn.cursor()
            cur.execute(
                "SELECT c.reltuples::bigint,"
                " pg_size_pretty(pg_total_relation_size(c.oid)),"
                " COALESCE(obj_description(c.oid, 'pg_class'), '')"
                " FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace"
                " WHERE n.nspname=%s AND c.relname=%s",
                (schema, name))
            row = cur.fetchone()
            if row is None:
                raise _DbError(f'{schema}.{name} не найдена в pg_class')
            est, size, comment = row
            cur.execute(
                "SELECT count(*) FROM information_schema.columns"
                " WHERE table_schema=%s AND table_name=%s",
                (schema, name))
            ncols = cur.fetchone()[0]
            return est, size, ncols, comment

        def on_done(res):
            if seq != self._info_seq:
                return  # устаревший ответ — игнорируем
            est, size, ncols, comment = res
            est_s = f'{est:,}'.replace(',', ' ') if est and est > 0 else '—'
            kind_s = _KIND_LABEL_C.get(kind, kind)
            html = (f'<b>{esc(f"{schema}.{name}")}</b> <span style="color:gray">'
                    f'({esc(kind_s)})</span><br>'
                    f'Строк (оценка): {est_s} · Колонок: {ncols}<br>'
                    f'Размер: {esc(size)}')
            if comment:
                html += f'<br><i>{esc(comment)}</i>'
            self._info.setText(html)

        def on_fail(m):
            if seq != self._info_seq:
                return
            self._info.setText(
                f'<b>{esc(f"{schema}.{name}")}</b><br>'
                f'<span style="color:#c62828">Ошибка метаданных: {esc(m)}</span>')

        w = _Worker(self._factory, job, database=self._database, parent=self)
        w.done.connect(on_done)
        w.failed.connect(on_fail)
        self._info_worker = w   # отдельный атрибут — не трогаем загрузчик списка
        self._track(w)
        w.start()

    def refresh(self):
        self._load_tables()

    def cancel(self):
        self._info_timer.stop()
        for w in list(self._workers):
            w.cancel()
        self._workers.clear()
        self._worker = None
        self._info_worker = None

    def _on_activate(self, it):
        data = it.data(Qt.UserRole)
        if data is None:
            return
        name, _kind = data
        self.openTable.emit(self._database, self._schema, name)

    def _menu(self, pos):
        it = self._list.itemAt(pos)
        if it is None or it.data(Qt.UserRole) is None:
            return
        name, _kind = it.data(Qt.UserRole)
        menu = QMenu(self)
        act_open = menu.addAction('Открыть')
        act_console = menu.addAction('Открыть в консоли (SELECT)')
        act_refresh = menu.addAction('Обновить список')
        a = menu.exec(self._list.viewport().mapToGlobal(pos))
        if a == act_open:
            self.openTable.emit(self._database, self._schema, name)
        elif a == act_console:
            self.console_sql.emit(
                f'SELECT * FROM {_qtable(self._schema, name)} LIMIT 200;')
        elif a == act_refresh:
            self._load_tables()

    console_sql = Signal(str)


_KIND_LABEL_C = {'r': 'таблица', 'p': 'таблица (секц.)', 'v': 'представление',
                 'm': 'мат. представление'}


# # Главный виджет и окно (контракт: PostgresToolWidget / PostgresToolWindow)

