# Кусок 7: db_viewer на kernel DbSession (снятие psycopg2)

Дата: 2026-11-11
Супер-документ: docs/specs/2026-11-09-hybrid-rust-port-design.md
Цель: убрать psycopg2 + psycopg2_binary.libs (6.6 МБ) из runtime/dist.

## Почему нельзя просто перебросить на существующий execute

- Kernel `execute` отдаёт `list[list]` без имён колонок (контракт
  куска 4: паритет asyncpg-Row по индексу) — data_grid показывает
  заголовки: нужны имена.
- `execute` запрещает args (args≠0 — явная ошибка) — а data_panel
  правит ячейки параметризованными UPDATE/DELETE и льёт CSV через
  execute_values. Инлайнировать значения в SQL нельзя (данные из
  файлов пользователя — инъекции).

## Решения

- **Ядро (cc-db):** `query_full(sql, params) -> QueryFull { columns:
  Vec<String>, rows: Vec<Vec<RowValue>> }` и `execute_params(sql,
  params) -> u64` (rows affected). Параметры приходят строками
  (Option<String> → NULL); типизация — явными кастами в SQL
  (`$1::int8`), состав которых — на Python-стороне из метаданных
  таблицы (viewer уже читает information_schema.columns).
- **Мост:** `db_query_full`, `db_execute_params`, `db_cancel` — sync
  (block_on + allow_threads), вызываются из QThread напрямую.
- **viewer:** `_ConnFactory` → kernel DbSession (перебор паролей и
  28P01-continue уже в ядре); TimeZone/UTC — `SET` после connect;
  statement_timeout — query_timeout ядра (CancelRequest в полёте,
  соединение живо); `conn.cancel()` воркера → `db_cancel`.
- **Транзакции записи:** батч-импорт — `BEGIN; ...; COMMIT;` одной
  строкой (batch_execute, simple protocol, без параметров: значения
  инлайнются с экранированием через pg-quoting-хелпер Python; guarding
  на тестах). Одиночные правки ячеек — execute_params, автокоммит.

## Контракты

- Контракт куска 4 не ломается: `DBSession.execute` остаётся без
  args; новые методы — только на мосту и в viewer.
- Ни один пароль не попадает в лог/repr.
- Отмена запроса точна только при одном запросе в полёте (существующий
  инвариант; viewer-воркеры однозапросные).
- CSV/выгрузки/вкладки — визуал не меняется.

## Задачи

1. cc-db: query_full/execute_params/cancel (Rust TDD).
2. Мост: три pyfunction; pytest test_db_bridge.py.
3. viewer: workers/_ConnFactory, sql.py (курсоры → список строк),
   data_panel (параметризованные записи, импорт).
4. Живая проверка на .97: таблицы открываются, правка ячейки, импорт
   CSV; build_dist: psycopg2 → SKIP_PKGS; AGENTS.md; merge.
