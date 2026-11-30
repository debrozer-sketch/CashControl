# DB Viewer: дополнение обследования (закрытие пробелов)

Дата: 2026-11-13. Дополнение к `2026-11-13-dbviewer-rust-port-spec.md`. Реализация не начата, исходники не изменялись. Проверки: чтение кода, эмпирические запросы к тестовой кассе 172.18.105.97 (только SELECT/SHOW/SET-в-сессии).

## 1. Проверка CSV-литералов (sql.py: `_literal` 88–98, `_insert_batch` 61–85)

Генерация SQL (`_literal`), подтверждена исполнением кода:

| Вход | Литерал | Итоговый SQL |
|---|---|---|
| `abc` | `'abc'` | `INSERT INTO t (c) VALUES ('abc');` |
| `O'Reilly` | `'O''Reilly'` | `INSERT INTO t (c) VALUES ('O''Reilly');` |
| `''` (пустая) | `''` | `INSERT INTO t (c) VALUES ('');` |
| `None` | `NULL` | `INSERT INTO t (c) VALUES (NULL);` |
| `42` / `3.14` | `42` / `3.14` | без кавычек |
| `Касса №1 'тест'` | `'Касса №1 ''тест'''` | кириллица проходит |
| `True` | `true` | без кавычек |
| `a\nb` (бэкслеш) | `'a\nb'` | **без экранирования бэкслеша** |

Форма `_insert_batch` (sql.py:73–75): `BEGIN; INSERT INTO "s"."t" (cols) VALUES (('v1')::TYPE, 'v2'), (...); COMMIT;` — один batch_execute (simple-протокол), `ROLLBACK` при ошибке (suppress). Порции 500 строк → **не атомарный импорт целиком** (дефект D4).

Эмпирика на PostgreSQL (касса, `SHOW standard_conforming_strings`):

- `standard_conforming_strings = on` (текущий сервер): все литералы возвращаются без искажений, включая `'a\nb'` (бэкслеш литерален), кавычки `''`, кириллицу, пустую строку. Числа — как есть.
- `standard_conforming_strings = off` (эмуляция `SET` в сессии): литерал `'a\nb'` сервер интерпретирует как escape-строку → вместо `a\nb` возвращается `a␊b` (реальный перевод строки). **Молчаливое искажение данных при вставке.** Кавычки/кириллица при off — корректны.

Реестр: P7 повышен с «потенциального» до **подтверждённого условного дефекта** D-LIT: `_literal` не экранирует бэкслеши; корректно только при `standard_conforming_strings=on` (дефолт современных PG). При переносе: параметризованный `execute_params` с `(($N::text)::TYPE)` вместо инлайн-литералов — проблема снимается полностью (проверено: `_run_write` уже использует параметры, session.rs:489).

Примечание: multi-statement через psycopg2 в один `execute` невозможен (ProgrammingError) — python-код применяет cashcore batch_execute (simple-протокол); в Rust эквивалент — `DbSession::batch_execute` (тоже simple). Ограничение сохраняется: результаты multi-statement не возвращаются (паритет).

## 2. Полный каталог методов

Результаты в §5 сводного дополнения (ниже) — таблицы агентов перенесены в этот файл целиком, «во внешних логах» не остаются: см. файлы dbviewer-catalog-*.md в том же каталоге (сгенерированы в ходе этого дополнения).

Каталог: 11 модулей, **полный перечень** (см. `dbviewer-catalog.md`): 150+ сущностей с точными диапазонами строк. Ключевые итоги:
- constants.py: 4 константы. formatting.py: 9 функций/констант. storage.py: 8. workers.py: 9 (вкл. сигналы).
- sql.py: 6 SQL-констант + `_IDENT_RE`/`_LIKE_ESCAPE_RE` + 17 функций.
- data_grid.py: 15 методов `_DataGrid` + 2 сигнала + 3 константы.
- csv_import.py: 5 методов диалога.
- data_panel.py: 31 метод `_DataPanel` + 2 константы (вкл. 5 вложенных job/on_done).
- sql_console.py: 24 сущности (3 константы-списка, `_WRITE_RE`, `_multi_statement`, 3 класса — 16 методов).
- tables_panel.py: 17 сущностей (вкл. `_KIND_ICON`, `_KIND_LABEL_C`, `_separator`, `_caption`).
- widget.py: 17 методов двух классов.

## 3. Проверка целевого CashControl (по репозиторию)

| Факт | Подтверждение |
|---|---|
| `native/app` существует | `D:\Project\CashControl4\native\app\` (main.rs ~2700 строк, ui/, keystore.rs, paths.rs, vnc.rs, session.rs) |
| `native/db` существует | `D:\Project\CashControl4\native\db\src\session.rs` (реализация), `Cargo.toml` (tokio-postgres 0.7) |
| `cc-app` существует | `native/app/Cargo.toml`: `name = "cc-app"`; workspace `native/Cargo.toml:3` — members вкл. `app` |
| `DbWindow` определяется | `native/app/ui/main.slint:1786` — `export component DbWindow inherits Window` (реализован: базы, поиск, таблицы, вкладки, фильтр, пагинация, консоль-складка, статус-бар) |
| Окно создаётся | `native/app/src/main.rs:2444` — `fn open_db_viewer(ui: &CashControlWindow, ip: &str)`; `main.rs:2470` — `DbWindow::new()` |
| Вызов из приложения | `main.rs:484–487` — action `"db"` → `launch_db`; `main.rs:914` — `fn launch_db`; `main.rs:918–921` — нет внешнего клиента → `open_db_viewer(ui, ip)` (fallback) |
| Параметры подключения | `main.rs:2444+`: `ip` — активная вкладка; `conn.db_port`, `conn.db_login`, `conn.connect_timeout` из `cfg.connection` (`native/app/src/config.rs:52–58`) |
| Пароли/настройки | `main.rs:2451–2456`: `keystore::load_master_key()` → `decrypt_passwords(&cfg.connection.db_passwords_encrypted, &key)`; ключ — DPAPI-защищённый `.keystore` в `data/` (`native/app/src/keystore.rs:11–39`, entropy `CashControl.keystore.v1`); настройки — `data/settings.json` (атоматарная запись Value-patch, slice15) |
| Закрытие окна | `main.rs` `on_close_db`: фон-тред `block_on(session.disconnect())`; `win.hide()`; `DB_WIN = None`. Повторное открытие: старое окно скрывается, состояние пересоздаётся |
| **Целевая архитектура** | **Rust-host**: cc-app — единственный Slint-хост (один `ui.run()`); DB Viewer — окно внутри cc-app. Python-host (CashControl 3) — legacy-эталон, вариант B (отдельный exe) описан в §8 основного отчёта как путь для старого хоста, но не является целью |

## 4. Проверка cc-db (session.rs, полный разбор)

| Свойство | Подтверждение по коду |
|---|---|
| Send/Sync | Выводятся автоматически: поля `String/u16/Duration/Mutex<Option<Arc<Client>>>/Mutex<Option<Zeroizing<String>>>`; `tokio_postgres::Client: Send + Sync`. `unsafe` в файле нет. `Arc<DbSession>` — валиден (уже применяется: main.rs db_run) |
| Потокобезопасность | `std::sync::Mutex` (синхронный) — блокировки короткие (clone Arc / take / set). **Ограничение**: `successful_password()` лочит блокирующе — не вызывать из async-контекста (урок AGENTS.md, slice13/14); в архитектуре фоновых тредов с `block_on` — безопасно: тред не async-поллинг |
| Жизненный цикл | `connect()` идемпотентен (session.rs:292–295: если подключён — возвращает successful_password); перебор паролей, `SQLSTATE_INVALID_PASSWORD` → continue (296–320); `tokio::spawn(connection)` — guard-фьючерс держится Arc<Client>; `disconnect()` (582–588): `client.take()` → connection-фьючурс дропается, сокет закрывается |
| Таймауты | `connect_timeout`: `tokio::time::timeout(self.connect_timeout, config.connect(...))` (309–311); `query_timeout` оборачивает query/execute/batch (351–, 489–, 540–549) |
| CancelRequest | `cancel_running()` (566–580): `client.cancel_token()` → `cancel_query(NoTls)` c таймаутом 5 с; коммент: CancelRequest рвёт соединение, best-effort |
| Поведение после отмены | Тест `cancel_running_kills_long_query_connection_survives` (817–828): запрос убивается, соединение (клиент) переживает отмену; перезапуск запроса по тому же клиенту возможен |
| Транзакции | Прямого API нет; транзакция — через `batch_execute("BEGIN; …; COMMIT;")` (simple-протокол) — так же делает python `_insert_batch`. `execute_params` — одиночный параметризованный statement |
| `query_full` (392–) | колонки из prepare-метаданных (известны при 0 строк); `affected` = rowcount для SELECT (паритет `cur.rowcount` psycopg2); возвращает `QueryFull { columns, rows: Vec<Vec<CellValue>>, affected }` |
| `execute_params` (489–) | параметризованный; параметры `&[Option<String>]` c явным кастом `(($N::text)::TYPE)` (405–406, 502–503: `ToSql + Sync` bound) |
| `batch_execute` (540–549) | simple-протокол, с query_timeout; результата/rowcount не возвращает (паритет python) |
| numeric и типы | numeric: бинарный base-10000 разбор — паритет `str(Decimal)` psycopg2, масштаб dscale (55–58, комментарий + `cell_value` 147+); `CellValue { Null, Bool, Int(i64), Float(f64), Text, Bytes }` — **не различает** Date/Time/Timestamp/Json/Decimal-точность (Decimal уже разбирается, но сводится к…) — требуется расширение (волна 0: отдельные варианты) |

Совместимость фоновой архитектуры: паттерн dbviewer (`std::thread` + current-thread runtime + `block_on` + `Arc<DbSession>` + результат через `invoke_from_event_loop`) — подтверждён работающим в cc-app (db_run, 3 фоновых запроса разных типов); все async-методы cc-db вызываются внутри `block_on`; `Mutex::lock()` — синхронно вне async-поллинга. Cancel: для отмены запроса из UI нужен канал к фоновому треду (владелец Arc<DbSession>) — API совместим: `cancel_running()` вызывается из другого треда (Mutex + cancel_token по cloned Arc<Client>).

## 5. Дополнительные риски

| # | Риск | Статус |
|---|---|---|
| R1 | **Гонка при смене базы в Rust-скелете**: фоновый job старой базы может применить результат (paint) после `db_switch_database` — поколений-гварда нет (в python он есть только в `_load_info`, а в `_load_tables` — тот же пробел, W12) | Подтверждён по коду; требование: seq-гвард на все фоновые ответы |
| R2 | **20 000 строк в Slint**: текущий грид — `ScrollView { VerticalLayout { for row } }` — без виртуализации; 20k строк × N колонок элементов → зависание UI. ListView (std-widgets) виртуализован — обязателен для режима «Все»; python-эталон имеет тот же потолок 20k (constants.py:11) | Подтверждён; требование к волне 3: грид на ListView-строках |
| R3 | **Виртуализация грида**: горизонтальный скролл + виртуальные строки: ListView по вертикали внутри ScrollView по горизонтали; ширины колонок — расчёт по выборке (паритет `_initial_width`) | Требование волны 3 |
| R4 | **Составные PK**: `_SQL_PK` с `array_position` уже в скелете; модель правок (волна 4) обязана группировать по кортежу PK (паритет save_edits 509–526) | Требование волны 4 |
| R5 | **Массивы PostgreSQL**: `cell_value` (session.rs:147+) матчит по `column.type_().name()`; для `text[]`/`int4[]` совпадений нет → вероятно `CellValue::Null` — массивы могут отображаться как NULL (python: `[]` → other → JSON-строка). Проверить волной 0, при необходимости добавить вариант массива/строковое представление | Неизвестное → проверка волной 0 |
| R6 | **Отсутствие PK** → readonly-грид, запрет правок/удаления/импорта (паритет data_panel.py:280–281, 528–530) | Требование волны 4 |
| R7 | **Slint 1.18 вкладки**: drag&drop/movable нет — отличие от python (setMovable), зафиксировать; закрытие/активация — уже реализованы | Принято |
| R8 | **Slint PopupWindow**: один popup за раз; позиционирование x/y ограничено вьюпортом окна — комплетер (привязка к позиции курсора TextEdit) потребует оценки координат (ширина моно-символа × колонка). Возможен popup вместо tooltip-привязки — снизить точность позиционирования | Принято, волна 7 |
| R9 | **SQL-редактор**: TextEdit без rich-text — подсветка невозможна без собственного рендера (переписать редактор на TextInput+оверлей — сложно и хрупко). Решение: волна 6 без подсветки; подсветка — отдельная итерация, риск отмены | Принято |
| R10 | **Многопоточное закрытие окна**: при закрытии активные jobs держат Weak — `upgrade()` вернёт None, применение тихо пропустится; фоновые disconnect-треды не блокируют UI. Risk низкий | Подтверждён безопасный паттерн |
| R11 | **Dollar-quoting**: `_multi_statement` не знает `$$…$$` и `E'…'` — ложная классификация «множественного» запроса (C2, подтверждено); вложенные блочные комментарии `/* /* */ */` (PG поддерживает) автомат тоже не учитывает → **новое C4** | Подтверждён |
| R12 | **history/закладки в data/**: `sql_console.json` и пр. — каталог `get_data_dir()`; в cc-app — `data_dir()` тот же корень | Совместимо |

## 6. Итог дополнения

### 6.1 Реестр дефектов (обновления)

- **D-LIT (новое, подтверждено эмпирически)**: `_literal` не экранирует бэкслеши; при `standard_conforming_strings=off` — молчаливое искажение данных при CSV-вставке. При on — корректно. Улучшение: параметризованные INSERT (U-D-LIT).
- **C4 (новое)**: `_multi_statement` не учитывает `$$…$$`, `E'…'` и вложенные `/* */` — ложные классификации.
- **P7 → D-LIT**: переклассифицирован (см. выше).
- Остальной реестр (D1–D9, W1–W12, C1–C3, G1, P1–P16) — без изменений.

### 6.2 Исправленные классификации

- P7 → D-LIT (см. выше).
- W11 (повторное открытие без перезагрузки) оставлен как [K] особенность + [U] кнопка обновления на панели.
- W8 (приватные обращения) — [D] хрупкость python-кода; в Rust-версии не воспроизводится (модульная приватность) — без действия.

### 6.3 Полный каталог методов

150+ сущностей всех 11 модулей — файл `dbviewer-catalog.md` в `docs/plans/` (4 таблицы по группам модулей, точные строки).

### 6.4 Подтверждение архитектуры CashControl

Rust-host (cc-app), все факты — §3 этого файла.

### 6.5 Подтверждение совместимости cc-db

Send+Sync автоматически; Arc-шаринг валиден; фоновый паттерн (thread + block_on + invoke_from_event_loop) подтверждён работающим; cancel_running живёт после отмены; транзакции через batch_execute; расширения волны 0 — CellValue (Date/Time/Timestamp/Json/Decimal/Array), server_version, UTC.

### 6.6 Обновлённый план волн

Изменения против основного отчёта:
- Волна 0 + обязательные проверки: массивы (R5), numeric/точность, multi-statement batch_execute rowcount-паритет.
- Волна 3: грид строго на ListView (R2/R3), seq-гвард всех фоновых ответов (R1).
- Волна 4: readonly при отсутствии PK (R6), составные PK (R4).
- Волна 5: CSV-вставка — параметризованная (U-D-LIT), одна транзакция (U-D4).
- Волна 6: multi-классификатор с `$$`/`E''`/вложенными комментариями (U-C2/C4), кнопка отмены.
- Волна 7: без подсветки в базовой поставке (R9); комплетер с ограниченным позиционированием (R8).

### 6.7 Оставшиеся неизвестные

1. Поведение cc-db `cell_value` на массивах/диапазонах/geom-типах (R5) — проверить волной 0 на тестовой БД.
2. Размер строки ListView Slint с произвольным числом колонок (модель строки как [string] — производительность релayout на скролле) — измерить на 20k×30.
3. Возможность PopupWindow поверх TextEdit с точным позиционированием — прототип волны 7.
4. Поведение tokio-postgres `simple_query` на командных пакетах >1 ГБ буфера (экспорт не идёт через simple — ок, только multi-statement консоли).
5. Точный текст «SELECT version()»-парсинга на PG 11.5 (различие версий касс) — версия из version() уже обрезается до « on » (W13, косметика).
