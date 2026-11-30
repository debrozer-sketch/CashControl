# DB Viewer: полный каталог сущностей

Источник: `src/cashcontrol/builtin/db_viewer/`. Формат: Файл | Функция | Строки | Назначение | Входы/выходы | Состояние | Зависимости.

## 1. constants.py, formatting.py, storage.py, workers.py, sql.py

| Файл | Функция | Строки | Назначение | Входы/выходы | Состояние | Зависимости |
|---|---|---|---|---|---|---|
| constants.py | _PAGE_SIZES | 4 | размеры страницы + «Все» | — / tuple | — | — |
| constants.py | _HISTORY_LIMIT | 5 | лимит истории запросов | — / int | — | — |
| constants.py | _MAX_CONSOLE_ROWS | 6 | потолок строк консоли | — / int | — | — |
| constants.py | _MAX_TABLE_ROWS | 11 | потолок режима «Все» | — / int | — | — |
| formatting.py | _tc (fallback) | 17–18 | заглушка палитры (KeyError) | name → exc | — | — |
| formatting.py | _c | 21–30 | цвет темы | name → QColor | — | _tc |
| formatting.py | _qi | 33–34 | квотирование идентификатора | str → str | — | — |
| formatting.py | _qtable | 37–38 | квотированный schema.table | (s,t) → str | — | _qi |
| formatting.py | _mono | 41–44 | моношрифт | — → QFont | — | QFontDatabase |
| formatting.py | _fmt | 47–68 | значение → текст (NULL, UTC-даты, hex, json) | v → str | — | json, datetime |
| formatting.py | _kind | 71–92 | тип PG → категория | type → str | — | — |
| formatting.py | _EDITABLE | 95 | редактируемые категории | — / tuple | — | — |
| formatting.py | _parse_value | 98–133 | текст → значение (naive=UTC) | (text, coltype) → v | — | _kind, Decimal, json, datetime |
| formatting.py | _human | 136–141 | ошибка → текст (diag, 300 симв.) | e → str | — | re |
| storage.py | logger | 15 | логгер модуля | — → logger | — | get_logger |
| storage.py | _DbError | 18–19 | доменная ошибка | — / Exception | — | — |
| storage.py | _data_dir | 22–23 | каталог данных | — → Path | — | get_data_dir |
| storage.py | _load_json | 26–31 | чтение JSON (ошибка → default молча) | (name, default) → obj | — | _data_dir, json |
| storage.py | _save_json | 34–45 | запись JSON (ошибка → warning) | (name, obj) → файл | файл на диске | _data_dir, json, logger |
| storage.py | _icon | 48–55 | иконка с фолбэком | name → QIcon | — | FluentIcon, QApplication |
| storage.py | _Busy | 58–70 | счётчик занятости | — / — | _n, _p | — |
| storage.py | _Busy.__init__ | 59–60 | инициализация | progress → — | _n, _p | — |
| storage.py | _Busy.start | 62–64 | +1, show | — → — | _n+1 | _p.show |
| storage.py | _Busy.stop | 66–69 | −1; hide при 0 | — → — | _n−1 | _p.hide |
| workers.py | STATEMENT_TIMEOUT_MS | 15 | серверный таймаут 120000 мс | — / int | — | — |
| workers.py | SESSION_TIMEZONE | 21 | зона сессии UTC | — / str | — | — |
| workers.py | _ConnFactory | 24 | фабрика соединений cashcore | — / — | host, port, user, passwords, database | — |
| workers.py | _ConnFactory.__init__ | 26–29 | параметры подключения | (...) → — | поля | — |
| workers.py | _ConnFactory.connect | 31–48 | connect + SET TimeZone; ошибка → _DbError | database? → conn | — | _kernel, conn.*, _DbError, _human |
| workers.py | _ConnFactory._kernel | 50–56 | DbSession (таймауты 5/120) | db → DbSession | — | cashcore |
| workers.py | _Worker | 59 | QThread фон-выполнения | — / — | _factory, _fn, _database, _conn | QThread, Signal |
| workers.py | _Worker.done (Signal) | 60 | успех | object → слоты | — | Signal |
| workers.py | _Worker.failed (Signal) | 61 | ошибка | str → слоты | — | Signal |
| workers.py | _Worker.__init__ | 63–66 | сохранение параметров | (...) → — | поля | super().__init__ |
| workers.py | _Worker.run | 68–83 | connect → fn → done/failed; disconnect в finally | — → — | _conn | factory.connect, isInterruptionRequested, _human |
| workers.py | _Worker.cancel | 85–98 | прерывание + conn.cancel + wait(1500) | wait_ms? → — | — | conn.cancel, self.wait |
| sql.py | _LIKE_ESCAPE_RE | 15 | экранирование `\ % _` | — / regex | — | re |
| sql.py | _SQL_DATABASES | 17 | список баз | — / SQL | — | — |
| sql.py | _SQL_TABLES | 18–20 | таблицы/вьюхи схемы + оценка | — / SQL | — | — |
| sql.py | _SQL_COLUMNS | 21–25 | метаданные колонок | — / SQL | — | — |
| sql.py | _SQL_PK | 26–29 | PK-колонки по порядку | — / SQL | — | — |
| sql.py | _SQL_ESTIMATED | 30–31 | reltuples | — / SQL | — | — |
| sql.py | _SQL_COMPLETION | 32–36 | каталог автодополнения | — / SQL | — | — |
| sql.py | _ident | 39–41 | квотирование идентификатора | name → str | — | — |
| sql.py | _pg_type | 44–47 | тип как цель каста | type → str | — | — |
| sql.py | _py_to_param | 50–58 | значение → строковый параметр | v → str/None | — | — |
| sql.py | _insert_batch | 61–85 | батч INSERT (BEGIN/COMMIT, ROLLBACK при ошибке) | (conn, qtable, cols, rows, meta, mapped) → int | — | _literal, _pg_type, batch_execute |
| sql.py | _literal | 88–98 | SQL-литерал (бэкслеши не экранируются — D-LIT) | v → str | — | — |
| sql.py | _load_meta | 101–111 | колонки+PK+оценка | (conn, worker, s, t) → dict | — | _qtable, _SQL_*, query_full, _DbError |
| sql.py | _IDENT_RE | 116 | имя колонки в фильтре | — / regex | — | re |
| sql.py | _split | 119–132 | разбивка по запятым вне кавычек | text → list[str] | — | — |
| sql.py | _parse_literal | 135–151 | литерал фильтра | raw → v / ValueError | — | re |
| sql.py | _build_where | 154–198 | фильтр → AND-цепочка (ValueError) | (text, columns) → str | — | _split, _IDENT_RE, _ident, _parse_literal, _literal |
| sql.py | _search_where | 201–229 | ILIKE-поиск через ::text | (text, columns, only_col?) → str/None | — | _LIKE_ESCAPE_RE, _literal, _ident |
| sql.py | _quick_empty_where | 235–258 | NULL или пустая строка | (columns, only_col?) → str/None | — | _ident |
| sql.py | _quick_filled_where | 261–274 | все заполнены | (columns, only_col?) → str/None | — | _ident |
| sql.py | _QUICK_FILTERS | 277–280 | реестр quick-фильтров | — / dict | — | _quick_* |
| sql.py | _sel_query | 283–294 | SELECT с WHERE/ORDER BY/LIMIT/OFFSET | (...) → str | — | _ident |
| sql.py | _load_page | 297–343 | страница: мета+фильтры+count+усечение 20k | (...) → dict | — | _load_meta, _build_where, _search_where, _QUICK_FILTERS, _sel_query |
| sql.py | _csv_cell | 348–368 | ячейка CSV; safe: anti-injection | (v, safe?) → str | — | _fmt, json, datetime |
| sql.py | _json_value | 371–376 | значение → JSON | v → v | — | _fmt |
| sql.py | _export_rows | 379–404 | экспорт CSV utf-8-sig ';' / JSON | (...) → int | файл на диске | _sel_query, _csv_cell, _json_value, query_full, csv, json |

## 2. data_grid.py, csv_import.py

| Файл | Функция | Строки | Назначение | Входы/выходы | Состояние | Зависимости |
|---|---|---|---|---|---|---|
| data_grid.py | _DataGrid | 38–294 | грид данных (QTableWidget) | — / виджет | сигналы+поля | QTableWidget |
| data_grid.py | dirtyChanged (Signal) | 39 | есть несохранённые правки | bool → слоты | — | Signal |
| data_grid.py | openInConsole (Signal) | 40 | SQL SELECT в консоль | str → слоты | — | Signal |
| data_grid.py | __init__ | 46–71 | настройка вида/состояния; подключение сигналов | parent → — | _columns, _pk, _dirty, _loading, _readonly | QAbstractItemView, _mono |
| data_grid.py | _fit_columns | 73–93 | раздать излишек ширины колонкам | — → — | ширины колонок | viewport, setColumnWidth |
| data_grid.py | resizeEvent | 95–99 | пересчёт ширин при ресайзе | e → — | ширины | super, _fit_columns |
| data_grid.py | set_model | 101–137 | заливка страницы (текст=_fmt, оригинал в UserRole; readonly/PK/типы; NULL-стиль) | (columns, pk, rows, readonly) → — | _columns/_pk/_dirty/_readonly | QTableWidgetItem, _fmt, _kind, _EDITABLE, _c, _fit_columns |
| data_grid.py | clear_model | 139–147 | полная очистка | — → — | _columns/_pk/_dirty пусто | setRowCount/ColumnCount |
| data_grid.py | dirty (property) | 149–151 | признак правок | — → bool | — | _dirty |
| data_grid.py | _on_item_changed | 153–163 | фиксация/снятие правки; dirtyChanged | item → — | _dirty, фон | _fmt, UserRole, _mark |
| data_grid.py | _mark | 165–174 | подсветка грязной ячейки | (r, c, dirty) → — | фон | _c, QBrush |
| data_grid.py | edits | 176–182 | правки → [(r, c, parsed)]; ValueError наружу | — → list | — | _parse_value, _dirty, _columns |
| data_grid.py | set_cell_value | 184–197 | программная установка значения (NULL-меню) | (r, c, v) → — | _dirty[(r,c)], текст, фон | _fmt, _mark, QBrush |
| data_grid.py | _initial_width | 199–213 | ширина по заголовку+200 строкам, [60, 400] | c → int | — | fontMetrics |
| data_grid.py | _on_double_clicked | 215–219 | нередактируемая → просмотр | item → — | — | show_cell_dialog |
| data_grid.py | show_cell_dialog | 221–259 | модальный просмотр (json indent=2) + Копировать | — → — | QDialog | _qtable, _mono, clipboard, feedback |
| data_grid.py | _menu | 261–291 | меню: просмотр, копирование, Установить NULL, SELECT в консоль | pos → — | _dirty | QMenu, clipboard, _kind, _EDITABLE, _qtable |
| data_grid.py | set_source | 293–294 | запомнить schema/table | (s, t) → — | _schema, _table | — |
| csv_import.py | _CsvImportDialog | 25–131 | диалог импорта CSV | — / QDialog | _targets, _mapping_combos, _map_rows | QDialog |
| csv_import.py | __init__ | 26–72 | UI: файл/кодировка/разделитель/заголовки/превью/маппинг; _header.changed НЕ подключён (D1) | (parent, target_columns) → — | поля; OK off | LineEdit, ComboBox, QTableWidget |
| csv_import.py | _browse | 74–77 | выбор файла *.csv | — → путь | _file_edit | QFileDialog |
| csv_import.py | _load_preview | 79–124 | превью 15 строк (читает файл целиком — D2); маппинг; автоподбор; OK без валидации (D7) | — → — | _map_rows, _mapping_combos, _preview, _btn_ok | csv.reader, ComboBox |
| csv_import.py | result_options | 126–131 | параметры импорта | — → dict | — | виджеты |

## 3. data_panel.py

| Файл | Функция | Строки | Назначение | Входы/выходы | Состояние | Зависимости |
|---|---|---|---|---|---|---|
| data_panel.py | _SEARCH_DEBOUNCE_MS | 51 | дебаунс поиска (350) | — / int | — | — |
| data_panel.py | _LAST20_LABEL | 53 | метка «Последние 20» | — / str | — | — |
| data_panel.py | _DataPanel | 56–715 | панель открытой таблицы | — / QWidget | все поля ниже | QWidget, _DataGrid, _Worker |
| data_panel.py | __init__ | 58–198 | сборка UI (фильтр, кнопки, поиск, quick, грид, пагинация, Delete) | (factory, db, s, t, parent) → — | _meta, _page, _order, _filter_text, _search_text, _search_column, _quick, _total, _worker, _truncated, _workers, _size_idx=1 | SearchLineEdit, PushButton, ToolButton, QTimer, ComboBox, CheckBox, _DataGrid, QShortcut, QProgressBar |
| data_panel.py | _start_worker | 202–213 | учёт воркера (защита abort) | w → — | _worker, _workers | _Worker.finished |
| data_panel.py | shutdown | 215–222 | стоп таймера + cancel воркерам | — → — | _workers, _worker | _Worker.cancel, QTimer.stop |
| data_panel.py | open | 224–248 | загрузка страницы (last20: limit 20, __pk__ DESC) | — → (async) | читает состояние | _Worker, _load_page, _busy |
| data_panel.py | _busy | 250–251 | индикатор занятости | on → — | _lbl_progress | QProgressBar |
| data_panel.py | _on_loaded (внутр.) | 253–281 | приём payload: readonly=not pk; reverse last20; перестройка комбобокса колонок; пагинация | payload → — | _meta, _total, _truncated, _search_column | _grid.set_model, _update_pagination, _update_search_label |
| data_panel.py | _apply_search | 283–295 | поиск: текст+колонка, стр. 1, дедуп, discard-гвард | — → — | _search_text, _search_column, _page | _confirm_discard, reload |
| data_panel.py | _on_quick_toggled (внутр.) | 297–312 | quick «Пустые»; откат чекбокса при отказе | checked → — | _quick, _page, _chk_empty | _confirm_discard, reload, blockSignals |
| data_panel.py | _reset_search | 314–321 | сброс поиска (фильтр не трогает) | — → — | _search_text, _search_column, _page | _confirm_discard, reload |
| data_panel.py | _update_search_label | 323–334 | «найдено N» / красное «не найдено» | count → — | _lbl_search | QLabel |
| data_panel.py | _on_failed (внутр.) | 336–341 | ошибка загрузки: busy off, очистка, notify | msg → — | — | _busy, clear_model, feedback |
| data_panel.py | page_size (property) | 343–346 | размер; None для «Все»/last20 | — → int/None | — | _combo_size |
| data_panel.py | page_last20 (property) | 348–350 | режим last20 | — → bool | — | _combo_size |
| data_panel.py | reload | 352–356 | отмена воркера, очистка, open | — → — | — | _Worker.cancel, open |
| data_panel.py | apply_filter | 360–375 | фильтр с валидацией (ValueError → warning) | — → — | _filter_text, _page | _build_where, feedback, _confirm_discard, reload |
| data_panel.py | reset_filter | 377–392 | сброс фильтра+quick | — → — | _filter_text, _quick, _page | _confirm_discard, reload, blockSignals |
| data_panel.py | _on_sort (внутр.) | 394–412 | сортировка нет→ASC→DESC→нет | section → — | _order | _confirm_discard, reload, setSortIndicator |
| data_panel.py | _go_page | 414–423 | переход с клампом [1, pages] | p → — | _page | _confirm_discard, page_size, _total, reload |
| data_panel.py | _on_size_changed (внутр.) | 425–435 | размер страницы; откат комбобокса при отказе | — → — | _size_idx, _page | _confirm_discard, reload, blockSignals |
| data_panel.py | _update_pagination | 437–471 | метки/доступность по режимам | — → — | _lbl_page, prev/next, _lbl_total | page_last20, page_size, _total, _MAX_TABLE_ROWS |
| data_panel.py | _confirm_discard | 475–491 | гвард правок (confirm) | — → bool | — | feedback.confirm, _grid.dirty |
| data_panel.py | _on_dirty (внутр.) | 493–495 | enable Сохранить/Отменить | dirty → — | _btn_save, _btn_cancel | dirtyChanged, _meta['pk'] |
| data_panel.py | cancel_edits | 497–501 | откат правок из снимка | — → — | — | set_model, _last_rows, _on_dirty |
| data_panel.py | _last_rows (property) | 503–507 | снимок строк из UserRole | — → list[list] | — | item, UserRole |
| data_panel.py | save_edits | 509–526 | правки → группировка по PK (составные PK) → _run_write | — → — | — | grid.edits, _meta, _last_rows, _run_write |
| data_panel.py | delete_selected | 528–551 | выделение → подтверждение → _run_write('delete') | — → — | — | selectedItems, feedback.confirm, _qtable, _run_write |
| data_panel.py | _run_write | 553–625 | UPDATE/DELETE построчно БЕЗ транзакции (D9); аудит; mismatch → warning; reload | (kind, payload) → — | _worker | _ident, _pg_type, _py_to_param, execute_params, audit_log, feedback |
| data_panel.py | _run_write.job (внутр.) | 560–586 | генерация/выполнение запросов | (conn, worker) → int | локальные | execute_params |
| data_panel.py | _run_write.on_done (внутр.) | 592–614 | аудит успеха, уведомление, reload | n → — | — | audit_log, feedback, reload |
| data_panel.py | _run_write.failed (внутр.) | 616–624 | аудит ошибки, notify | m → — | — | audit_log, feedback |
| data_panel.py | export | 629–667 | экспорт: WHERE (suppress ValueError — D8)+поиск+quick; без лимита | fmt → файл | — | QFileDialog, _build_where, _search_where, _QUICK_FILTERS, _export_rows, _Worker |
| data_panel.py | export.job (внутр.) | 656–658 | фоновая выгрузка | (conn, worker) → int | — | _export_rows |
| data_panel.py | export.done/failed (внутр.) | 661–666 | busy off + notify | n/m → — | — | feedback |
| data_panel.py | import_csv | 669–715 | импорт: гард, discard-гвард, диалог, порции 500 → _insert_batch (D4) | — → — | — | _CsvImportDialog, csv.reader, _insert_batch, _DbError, _Worker, reload |
| data_panel.py | import_csv.job (внутр.) | 681–705 | чтение/маппинг/батчи; ''→NULL (D5); отмена между порциями | (conn, worker) → int | rows, inserted | _insert_batch, csv.reader, _DbError |
| data_panel.py | import_csv.done/failed (внутр.) | 708–714 | busy off, notify, reload при успехе | n/m → — | — | feedback, reload |

## 4. sql_console.py, tables_panel.py, widget.py

| Файл | Функция | Строки | Назначение | Входы/выходы | Состояние | Зависимости |
|---|---|---|---|---|---|---|
| sql_console.py | _multi_statement | 48–96 | подсчёт команд (строки/кавычки/комментарии); не знает `$$`, `E''`, вложенных `/* */` (C2, C4) | sql → bool | локальные флаги | — |
| sql_console.py | _SQL_KEYWORDS | 99 | ключевые слова | — / list | — | — |
| sql_console.py | _SQL_TYPES | 100 | типы PG | — / list | — | — |
| sql_console.py | _SQL_FUNCS | 101 | функции PG | — / list | — | — |
| sql_console.py | _WRITE_RE | 108–111 | регэксп write-запроса | — / regex | — | re |
| sql_console.py | _SqlHighlighter | 114–148 | подсветка; мультистрочные `/* */` не подсвечиваются (C2) | — / — | _rules | QSyntaxHighlighter, _c |
| sql_console.py | _SqlHighlighter.__init__ | 115–143 | правила (строки/комментарии — последними) | doc → — | _rules | re, QTextCharFormat |
| sql_console.py | _SqlHighlighter.highlightBlock | 145–148 | применение к блоку | text → раскраска | — | setFormat |
| sql_console.py | _SqlEdit | 151–181 | редактор: Ctrl+Enter/Ctrl+Space; Up/Down история | — / — | сигналы, _hist, _hist_pos | QPlainTextEdit, _mono |
| sql_console.py | _SqlEdit.__init__ | 155–158 | моношрифт, пустая история | parent → — | _hist=[], _hist_pos=−1 | _mono |
| sql_console.py | _SqlEdit.keyPressEvent | 160–178 | клавиши; история (вход из пустого поля, кламп, −1 → clear) | e → — | _hist, _hist_pos | Qt.Key, QTextCursor |
| sql_console.py | _SqlEdit.set_history | 180–181 | история извне | hist → — | _hist, _hist_pos | — |
| sql_console.py | _Completer | 184–260 | popup автодополнения | — / — | _editor, _tables, _columns, _list | QWidget, QListWidget |
| sql_console.py | _Completer.__init__ | 185–195 | список; itemActivated/itemClicked → _apply | editor → — | поля | QListWidget |
| sql_console.py | _Completer.set_data | 197–198 | таблицы+колонки | (tables, columns) → — | _tables, _columns | — |
| sql_console.py | _Completer._span | 200–205 | границы слова (alnum+_.$) | (text, pos) → (start, pos) | — | — |
| sql_console.py | _Completer.show_for | 207–237 | кандидаты (table.col / таблицы / пустое → 200 таблиц+слова); ≤300; у курсора | — → показать | геометрия | QTextCursor, mapToGlobal |
| sql_console.py | _Completer._apply | 239–247 | вставка кандидата | item → — | — | QTextCursor |
| sql_console.py | _Completer.keyPressEvent | 249–260 | Up/Down/Enter/Tab/Esc | e → — | _list.currentRow | QListWidget |
| sql_console.py | _SqlConsole | 263–616 | выдвижная консоль | — / — | _factory, _database, _hist, _bookmarks, _console_cfg, _confirm_write, _worker, _workers, _result_* | storage, _DataGrid, _Worker, feedback, constants |
| sql_console.py | _SqlConsole.__init__ | 265–275 | загрузка истории/закладок/конфига; UI | (factory, parent) → — | перечисленные | _load_json |
| sql_console.py | _start_worker | 277–286 | учёт воркера | w → — | _worker, _workers | _Worker.finished |
| sql_console.py | _build_ui | 288–365 | компоновка (кнопки, редактор+подсветка+комплитер, результат, прогресс) | — → — | виджеты | qfluentwidgets, QMenu, QProgressBar |
| sql_console.py | shutdown | 367–371 | cancel воркерам | — → — | _workers, _worker | _Worker.cancel |
| sql_console.py | set_database | 373–375 | база + статус; комплетер не трогает (W3) | db → — | _database | — |
| sql_console.py | set_sql | 377–384 | SQL в редактор (публичный API) | sql → — | _editor | — |
| sql_console.py | focus_editor | 386–387 | фокус | — → — | — | — |
| sql_console.py | _set_confirm_write | 389–392 | persist флага | on → — | _confirm_write, _console_cfg | _save_json |
| sql_console.py | _confirm_destructive | 394–412 | подтверждение по _WRITE_RE (preview 200) | sql → bool | — | _WRITE_RE, feedback.confirm |
| sql_console.py | execute | 414–480 | выполнение: гард воркера (C1), подтверждение, история ДО, мульти→batch_execute / одиночный→query_full (≤500) | sql? → — | _result_*, _btn_run | _multi_statement, _Worker, batch_execute/query_full |
| sql_console.py | execute.job (внутр.) | 430–451 | выбор протокола; усечение; timing | (conn, worker) → dict | t0 | time.monotonic |
| sql_console.py | execute.on_done (внутр.) | 456–471 | ok → «затронуто»; rows → грид, «показано N из total» | res → — | _result_*, _lbl_result | _DataGrid.set_model/clear_model |
| sql_console.py | execute.on_fail (внутр.) | 474–478 | статус + notify | msg → — | прогресс, _btn_run | feedback |
| sql_console.py | _push_history | 482–488 | дедуп с головой; лимит 100; persist | sql → — | _hist | _save_json |
| sql_console.py | set_completion_data | 490–491 | данные в комплетер | (tables, columns) → — | _completer | _Completer.set_data |
| sql_console.py | _complete | 493–495 | Ctrl+Space | — → — | — | _Completer.show_for |
| sql_console.py | _history_menu | 497–506 | меню 30 записей (80 симв., `\n`→⏎) | — → меню | _hist | QMenu |
| sql_console.py | _bookmark_menu | 508–526 | меню закладок (запуск/сохранить/управление) | — → меню | _bookmarks | QMenu |
| sql_console.py | _save_bookmark | 528–537 | имя через QInputDialog; перезапись; persist | — → — | _bookmarks | QInputDialog, _save_json, feedback |
| sql_console.py | _manage_bookmarks | 539–575 | диалог списка; удаление с confirm | — → — | _bookmarks | QDialog, QListWidget, feedback |
| sql_console.py | _manage_bookmarks.delete (внутр.) | 556–573 | удаление выбранной | — → — | _bookmarks | feedback.confirm, _save_json |
| sql_console.py | _export | 577–609 | экспорт результата (CSV safe / JSON) в воркере, файл локальный (P13) | fmt → файл | — | csv, json, QFileDialog, _csv_cell, _json_value, _Worker |
| sql_console.py | _export.job (внутр.) | 587–601 | запись файла | (conn, worker) → int | — | csv, json |
| sql_console.py | _copy_result | 611–616 | TSV в буфер + notify | — → — | _result_rows | clipboard, _csv_cell |
| tables_panel.py | _TablesPanel | 34–297 | левая панель | — / — | сигнал openTable; _factory, _database, _schema='public', _tables, _worker, _info_seq, _workers, _info* | _SQL_TABLES, _Worker, _DbError |
| tables_panel.py | _KIND_ICON | 40 | иконки по kind (r/p → DICTIONARY) | — / dict | — | FluentIcon |
| tables_panel.py | __init__ | 42–108 | компоновка (база, поиск, список, инфо, таймер 220 мс) | (factory, parent) → — | все поля | ComboBox, SearchLineEdit, QListWidget, QTimer |
| tables_panel.py | _caption (static) | 110–116 | подпись раздела | (text, parent) → QLabel | — | BodyLabel, _tc, font_size |
| tables_panel.py | set_databases | 117–124 | комбо баз (blockSignals), _load_tables | dbs → — | _db_combo | — |
| tables_panel.py | _on_db | 126–129 | смена базы + перезагрузка списка (консоль не уведомляется — W3) | db → — | _database | _load_tables |
| tables_panel.py | _load_tables | 131–147 | список таблиц в фоне (гонка без поколений — W12) | — → — | _tables, _worker, _workers | _SQL_TABLES, _Worker |
| tables_panel.py | _load_tables.job (внутр.) | 134–136 | запрос (name, kind) | (conn, worker) → list | — | query_full |
| tables_panel.py | _load_tables.on_done (внутр.) | 138–140 | применить + фильтр | items → — | _tables | _apply_search |
| tables_panel.py | _track | 149–152 | учёт воркера | w → — | _workers | _Worker.finished |
| tables_panel.py | _apply_search | 154–177 | фильтрация списка (только r/p — вьюхи скрыты), заголовок-счётчик | — → — | _list, _tables | _KIND_LABEL_C, _icon, _separator |
| tables_panel.py | _separator (static) | 179–188 | некликабельный заголовок группы | text → item | — | QBrush, _tc |
| tables_panel.py | _on_click | 190–204 | лёгкий отклик: имя/тип в _info (html.escape), таймер 220 мс | item → — | _info_target, _info | html.escape, _KIND_LABEL_C |
| tables_panel.py | _load_info | 206–259 | свойства таблицы (pg_class + count колонок); защита _info_seq | — → — | _info_seq, _info_worker | _Worker, _DbError, html.escape |
| tables_panel.py | _load_info.job (внутр.) | 216–231 | запрос (est, size, ncols, comment) | (conn, worker) → tuple | — | query_full |
| tables_panel.py | _load_info.on_done (внутр.) | 233–245 | показ свойств; устаревший seq — игнор | res → — | _info | _KIND_LABEL_C |
| tables_panel.py | _load_info.on_fail (внутр.) | 247–252 | ошибка красным; seq-гвард | m → — | _info | html.escape |
| tables_panel.py | refresh | 261–262 | публичная перезагрузка списка | — → — | — | _load_tables |
| tables_panel.py | cancel | 264–270 | стоп таймера + cancel воркерам | — → — | _workers, _worker, _info_worker | _info_timer.stop |
| tables_panel.py | _on_activate | 272–277 | двойной клик → openTable | item → сигнал | — | openTable |
| tables_panel.py | _menu | 279–295 | меню: Открыть, Открыть в консоли (SELECT LIMIT 200), Обновить | pos → — | — | QMenu, _qtable, console_sql |
| tables_panel.py | console_sql (Signal) | 297 | SQL для консоли | str → слоты | — | Signal |
| tables_panel.py | _KIND_LABEL_C | 300–301 | названия типов отношений | — / dict | — | — |
| widget.py | PostgresToolWidget | 41–279 | главный виджет клиента | — / — | _factory, _current_db, _server_version, _connected, _closing, _workers, _anim, _busy | _ConnFactory, _DataPanel, _SqlConsole, _TablesPanel, _Busy, feedback |
| widget.py | __init__ | 42–133 | сборка (шапка, сплиттер 260/860, вкладки, консоль 0↔300/180 мс, Ctrl+L, отложенный _connect) | (host, port, user, passwords, database?, parent) → — | все атрибуты | QSplitter, QStackedWidget, QShortcut, QPropertyAnimation |
| widget.py | _connect | 137–170 | подключение: _SQL_DATABASES + version(); неудача → тупик без retry (W2) | — → — | _connected, _server_version, _busy, _lbl_conn | _SQL_DATABASES, _Worker |
| widget.py | _connect.job (внутр.) | 143–146 | базы + version() | (conn, worker) → dict | — | query_full |
| widget.py | _connect.on_done (внутр.) | 148–157 | версия до « on », базы, метка, комплетер, notify | res → — | _connected, _server_version | feedback |
| widget.py | _connect.on_fail (внутр.) | 159–164 | метки ошибки + notify | msg → — | _busy, _lbl_conn, _lbl_host | feedback |
| widget.py | _update_conn_label | 172–180 | «база · версия» без логина/адреса | — → — | _lbl_host, _lbl_conn | re.sub |
| widget.py | _load_completion_data | 182–199 | комплетер-данные в фоне; ошибки молча (W1); колонки ≤200/таблица | — → — | локальный w | _SQL_COMPLETION, _Worker |
| widget.py | _load_completion_data.job (внутр.) | 183–193 | свёртка (nsp, rel, att) → {tables, columns} | (conn, worker) → dict | tables, columns | query_full |
| widget.py | _open_table | 203–216 | открытие: дедуп → активация без перезагрузки (W11); иначе панель+вкладка+open | (db, s, t) → — | _tabs, _center | _DataPanel |
| widget.py | _close_tab | 218–233 | _confirm_discard; panel.shutdown() ДО removeTab/deleteLater | idx → — | _tabs, _center | panel._confirm_discard/shutdown |
| widget.py | _refresh_tables | 235–237 | SYNC при _connected (без гварда повторного запуска) | — → — | — | _TablesPanel.refresh |
| widget.py | _open_console_sql | 239–242 | SQL в консоль + раскрытие + фокус | sql → — | — | set_sql, _toggle_console, focus_editor |
| widget.py | _toggle_console | 244–253 | анимация maxHeight 0/300; clearFocus при скрытии (доступ к _editor — W8) | force_open? → — | _anim, _btn_console | QPropertyAnimation |
| widget.py | _track | 255–258 | учёт воркера + busy.start | w → — | _workers, _busy | _Worker.finished |
| widget.py | _untrack | 260–263 | удаление + busy.stop | w → — | _workers, _busy | — |
| widget.py | shutdown | 265–275 | _closing; cancel последовательно (до N×1.5 с — W4); busy-счётчик не сбрасывается (W6); правки не спрашивает (W10) | — → — | _closing, _workers | panel.shutdown, _console.shutdown |
| widget.py | closeEvent | 277–279 | shutdown (мёртвый код для child — W7) | e → — | — | shutdown |
| widget.py | PostgresToolWindow | 282–307 | QMainWindow: AUMID, 1120×700, closeEvent → shutdown | — / окно | _widget | set_window_aumid, apply_window_icon |
| widget.py | PostgresToolWindow.__init__ | 284–299 | сборка окна | (host, port, user, passwords, database?, parent) → — | _widget | локальные импорты |
| widget.py | widget (property) | 301–303 | доступ к виджету (контракт интеграции) | — → PostgresToolWidget | — | — |
| widget.py | PostgresToolWindow.closeEvent | 305–307 | единственный рабочий путь закрытия | e → — | — | _widget.shutdown |
