"""CashControl DB viewer: data_grid."""
from __future__ import annotations

import json

from PySide6.QtCore import Qt, Signal
from PySide6.QtGui import (
    QBrush,
    QColor,
    QGuiApplication,
)
from PySide6.QtWidgets import (
    QAbstractItemView,
    QDialog,
    QHBoxLayout,
    QHeaderView,
    QMenu,
    QPlainTextEdit,
    QTableWidget,
    QTableWidgetItem,
    QVBoxLayout,
)
from qfluentwidgets import PushButton

from cashcontrol.builtin.db_viewer.formatting import (
    _EDITABLE,
    _c,
    _fmt,
    _kind,
    _mono,
    _parse_value,
    _qtable,
)
from cashcontrol.gui import feedback
from cashcontrol.gui.notification_manager import Level


class _DataGrid(QTableWidget):
    dirtyChanged = Signal(bool)
    openInConsole = Signal(str)

    _MAX_COL_W = 400    # потолок автоширины: длинные тексты не должны съедать окно
    _MIN_COL_W = 60
    _SAMPLE_ROWS = 200  # сколько строк смотрим при оценке ширины колонки

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setObjectName("DbGrid")
        self.setAlternatingRowColors(True)
        self._columns, self._pk, self._dirty = [], [], {}
        self._loading, self._readonly = False, False
        self.setSelectionBehavior(QAbstractItemView.SelectRows)
        self.setSelectionMode(QAbstractItemView.ExtendedSelection)
        self.setEditTriggers(QAbstractItemView.DoubleClicked |
                             QAbstractItemView.EditKeyPressed |
                             QAbstractItemView.SelectedClicked)
        self.verticalHeader().setVisible(False)
        self.verticalHeader().setDefaultSectionSize(26)
        # Interactive с шириной по содержимому вместо Stretch: раньше узкие
        # id и широкие тексты делили окно поровну, а потянуть границу
        # колонки было нельзя вовсе. StretchLastSection выключен: он делал
        # последнюю колонку резиновой, остальные — узкими. Свободное место
        # распределяется поровну (_fit_columns).
        self.horizontalHeader().setSectionResizeMode(QHeaderView.Interactive)
        self.horizontalHeader().setStretchLastSection(False)
        self.setWordWrap(False)
        self.setFont(_mono())
        self.itemChanged.connect(self._on_item_changed)
        self.itemDoubleClicked.connect(self._on_double_clicked)
        self.setContextMenuPolicy(Qt.CustomContextMenu)
        self.customContextMenuRequested.connect(self._menu)

    def _fit_columns(self):
        """Раздать свободное место окна колонкам поровну.

        После распределения по содержимому часто оставался пустой хвост
        справа: узкие колонки id слева, всё пустое пространство — у
        последней. Лишняя ширина делится на все колонки поровну; ширина
        по содержимому остаётся минимумом.
        """
        n = self.columnCount()
        if n == 0:
            return
        viewport_w = self.viewport().width()
        used = sum(self.columnWidth(c) for c in range(n))
        extra = viewport_w - used
        if extra <= 0:
            return
        add = extra // n
        if add <= 0:
            return
        for c in range(n):
            self.setColumnWidth(c, self.columnWidth(c) + add)

    def resizeEvent(self, e):
        super().resizeEvent(e)
        if self._loading:
            return
        self._fit_columns()

    def set_model(self, columns, pk, rows, readonly=False):
        self._loading = True
        try:
            self._columns, self._pk, self._dirty = columns, list(pk), {}
            self._readonly = readonly
            self.setColumnCount(len(columns))
            self.setHorizontalHeaderLabels([c['name'] for c in columns])
            hdr = self.horizontalHeader()
            hdr.setSectionResizeMode(QHeaderView.Interactive)
            # Тысячи setItem на видимой таблице планируют перерасчёт вьюпорта
            # на каждый вызов; гасим обновления на время заливки страницы.
            self.setUpdatesEnabled(False)
            try:
                self.setRowCount(len(rows))
                for c in range(len(columns)):
                    self.setColumnWidth(c, self._initial_width(c))
                for r, row in enumerate(rows):
                    for c, col in enumerate(columns):
                        v = row[c]
                        it = QTableWidgetItem(_fmt(v))
                        it.setData(Qt.UserRole, v)
                        editable = (not readonly and c not in self._pk
                                    and _kind(col['type']) in _EDITABLE)
                        if not editable:
                            it.setFlags(it.flags() & ~Qt.ItemIsEditable)
                        if v is None:
                            it.setForeground(QBrush(QColor(_c('text_secondary'))))
                            f = it.font()
                            f.setItalic(True)
                            it.setFont(f)
                        self.setItem(r, c, it)
            finally:
                self.setUpdatesEnabled(True)
            self.dirtyChanged.emit(False)
        finally:
            self._loading = False
        self._fit_columns()

    def clear_model(self):
        self._loading = True
        try:
            self.setRowCount(0)
            self.setColumnCount(0)
            self._columns, self._pk, self._dirty = [], [], {}
            self.dirtyChanged.emit(False)
        finally:
            self._loading = False

    @property
    def dirty(self):
        return bool(self._dirty)

    def _on_item_changed(self, item):
        if self._loading or self._readonly:
            return
        r, c = item.row(), item.column()
        if item.text() == _fmt(item.data(Qt.UserRole)):
            self._dirty.pop((r, c), None)
            self._mark(r, c, False)
        else:
            self._dirty[(r, c)] = item.data(Qt.UserRole)
            self._mark(r, c, True)
        self.dirtyChanged.emit(bool(self._dirty))

    def _mark(self, r, c, dirty):
        it = self.item(r, c)
        if it is None:
            return
        if dirty:
            col = QColor(_c('warning'))
            col.setAlpha(55)
            it.setBackground(QBrush(col))
        else:
            it.setBackground(QBrush())

    def edits(self):
        out = []
        for (r, c), _old in sorted(self._dirty.items()):
            it = self.item(r, c)
            out.append((r, c, _parse_value(it.text() if it else '',
                                           self._columns[c]['type'])))
        return out

    def set_cell_value(self, r, c, value):
        it = self.item(r, c)
        if it is None:
            return
        it.setData(Qt.UserRole, value)
        it.setText(_fmt(value))
        if value is None:
            it.setForeground(QBrush(QColor(_c('text_secondary'))))
            f = it.font()
            f.setItalic(True)
            it.setFont(f)
        self._dirty[(r, c)] = value
        self._mark(r, c, True)
        self.dirtyChanged.emit(True)

    def _initial_width(self, c):
        """Ширина колонки по содержимому: заголовок и выборка строк.

        Полный проход по всем строкам не нужен: хвост длинной таблицы
        почти никогда не отличается от начала, а 200 строк считают
        мгновенно даже для 30 колонок.
        """
        fm = self.fontMetrics()
        w = fm.horizontalAdvance(self._columns[c]['name']) + 28
        for r in range(min(self.rowCount(), self._SAMPLE_ROWS)):
            it = self.item(r, c)
            if it is not None:
                w = max(w, min(fm.horizontalAdvance(it.text()),
                               self._MAX_COL_W - 28) + 28)
        return max(self._MIN_COL_W, min(w, self._MAX_COL_W))

    def _on_double_clicked(self, item):
        # редактируемая ячейка — открывается редактор, viewer не нужен;
        # нередактируемая (PK, readonly-таблица, другой тип) — просмотр
        if not (item.flags() & Qt.ItemIsEditable):
            self.show_cell_dialog()

    def show_cell_dialog(self):
        """Полное содержимое ячейки с форматированием и переносами.

        Грид показывает одну строку с elide: длинный JSON или комментарий
        прочитать было невозможно без копирования во внешний редактор.
        """
        it = self.currentItem()
        if it is None:
            return
        r, c = it.row(), it.column()
        name = self._columns[c]['name'] if c < len(self._columns) else str(c)
        text = it.text()
        v = it.data(Qt.UserRole)
        if isinstance(v, (dict, list)):
            text = json.dumps(v, ensure_ascii=False, indent=2)
        dlg = QDialog(self)
        # Просмотр ячейки открывается на каждый двойной клик; без флага
        # мёртвые диалоги с QPlainTextEdit копились под гридом.
        dlg.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose, True)
        dlg.setWindowTitle(f'{_qtable(self._schema, self._table)} · '
                           f'строка {r + 1} · {name}')
        dlg.resize(640, 480)
        lay = QVBoxLayout(dlg)
        edit = QPlainTextEdit(dlg)
        edit.setPlainText(text)
        edit.setReadOnly(True)
        edit.setLineWrapMode(QPlainTextEdit.WidgetWidth)
        edit.setFont(_mono())
        lay.addWidget(edit, 1)
        btns = QHBoxLayout()
        btn_copy = PushButton('Копировать', dlg)
        btns.addStretch(1)
        btns.addWidget(btn_copy)
        lay.addLayout(btns)
        btn_copy.clicked.connect(
            lambda: (QGuiApplication.clipboard().setText(text),
                     feedback.notify('Скопировано', Level.SUCCESS,
                                     parent=dlg)))
        dlg.exec()

    def _menu(self, pos):
        menu = QMenu(self)
        act_view = menu.addAction('Показать содержимое ячейки…')
        act_cell = menu.addAction('Копировать ячейку')
        act_row = menu.addAction('Копировать строку')
        act_null = menu.addAction('Установить NULL')
        act_null.setEnabled(self.currentItem() is not None and not self._readonly)
        menu.addSeparator()
        act_sel = menu.addAction('Открыть в консоли как SELECT')
        a = menu.exec(self.viewport().mapToGlobal(pos))
        if a == act_view:
            self.show_cell_dialog()
        elif a == act_cell and self.currentItem():
            QGuiApplication.clipboard().setText(self.currentItem().text())
        elif a == act_row and self.currentRow() >= 0:
            r = self.currentRow()
            QGuiApplication.clipboard().setText('\t'.join(
                self.item(r, c).text() for c in range(self.columnCount())))
        elif a == act_null:
            for rg in self.selectedRanges():
                for r in range(rg.topRow(), rg.bottomRow() + 1):
                    for c in range(rg.leftColumn(), rg.rightColumn() + 1):
                        if c in self._pk or _kind(self._columns[c]['type']) \
                                not in _EDITABLE:
                            continue
                        it = self.item(r, c)
                        if it is not None and it.data(Qt.UserRole) is not None:
                            self.set_cell_value(r, c, None)
        elif a == act_sel:
            self.openInConsole.emit(
                'SELECT * FROM ' + _qtable(self._schema, self._table) + ' LIMIT 200;')

    def set_source(self, schema, table):
        self._schema, self._table = schema, table


# # Центральная панель данных: грид + фильтр + пагинация

