# Спека куска 5: сборщики информации — чистые функции над SSH-слоем ядра

Дата: 2026-11-10
Ветка: slice5-info
Дизайн: docs/specs/2026-11-09-hybrid-rust-port-design.md, п.5 порядка портирования.
Разведка: субагент, 2026-11-10 (карта 15 секций, ноль нативных зависимостей в info-слое).

## Область

Крейт `cc-info` в workspace (`native/info`): чистые функции двух видов
над SSH-слоем ядра, без сети и без async — вся сеть остаётся в
cc-ssh, вызовы идут из Python-коллекторов через существующий
`session.ssh.execute`.

1. **Probe-батчинг os+cpu.** Сейчас `os_info` делает до 6
   последовательных execute, `cpu_info` ещё 2 — каждый отдельный канал
   ядра (лимит 4) + to_thread + round-trip до TinyCore. Один
   shell-скрипт в ядре возвращает все поля KEY=VALUE: kernel, arch,
   hostname, os_type, os_version, cpu_model, cpu_cores. 8 exec → 2
   снимает главную причину таймаутов секций (очередь перед канальным
   семафором).
2. **psql-чтение.** Половина `core/info/collectors/_psql.py` (343
   строки): маркеры `CASHCONTROL_PSQL_NOT_FOUND`/`_SOCKET_MISS`,
   поиск клиента по PATH + 4 каталогам, сокет → TCP-fallback, guard
   read-only (запрет `-f`/`--file`/`\i`/write-глаголов), `clean_error`,
   `interpret` (четыре исхода: значение / нет psql / нет ключа /
   ошибка). Уезжает в ядро целиком: guard перестаёт быть обходимым из
   Python, маркеры команды и разбора перестают рассинхронизироваться
   (двойной боевой инцидент в истории). Заодно фикс дефекта
   _FILE_META_RE: паттерн (?:r|nnclude) не ловит \include —
   опечатка «nnclude»; портится в обеих сторонах как (?:r|nclude)`n   с тестом на \include.

## Не входит (границы)

- **Оркестратор InfoCollector (волны/воркеры/таймауты) остаётся в
  Python.** TomlCollector исполняет shell-команды из данных
  пользователя — ядро не должно стать исполнителем недоверенных
  команд; семантика очереди откалибрована под канальный лимит 4 и
  переносится без выгоды.
- **Файловые коллекторы** (keyboard, qrid, fiscal_printer,
  bank_terminal, loymax, dns, customer_display) — тривиальный
  cat+regex, остаются в Python.
- **Пишущая половина _psql** (`build_write_command`,
  `build_write_batch_command`, `read_value`) — код `internal/fixer.py`,
  запись остаётся решением оператора в Python. `read_value` остаётся
  в Python (композит exec+interpret), но строит команду через мост.
- **cash_type** (детектор по register-modules.xml + toml-правилам),
  TOML-коллекторы, `internal/` целиком, USB-маппинг, diagnostics/fixes.
- **cp1251-декодер loymax** остаётся в `core/ssh.py::_decode` — в
  переносимых командах не участвует.

## Контракты

### Probe

- Скрипт строится в ядре (`info_build_probe()`), логика — байт-в-байт
  паритет os_info/cpu_info: tinycore по `tinycore` в kernel ИЛИ
  `/etc/sysconfig/tcedir`; ubuntu по `/etc/lsb-release`; version —
  release.txt → regex `(\d+\.\d+)` из kernel → unknown; ubuntu —
  DISTRIB_RELEASE; unknown — PRETTY_NAME без кавычек. CPU —
  `grep 'model name' /proc/cpuinfo | head -1 | cut -d: -f2 | xargs` и
  `nproc 2>/dev/null || grep -c ^processor /proc/cpuinfo`.
- Разбор (`info_parse_probe(stdout) -> dict`): строка `KEY=VALUE`,
  сплит только по первому `=` (значения содержат `=` и пробелы),
  пустое значение → None, неизвестные строки игнорируются. Поля:
  `kernel, architecture, hostname, os_type, os_version, cpu_model,
  cpu_cores` — None при отсутствии строки (секция не валится целиком).
- Коллекторы os_info/cpu_info: один `session.ssh.execute(script)`,
  разбор через мост, `session.os_type/os_version/hostname` — как
  раньше; при неуспехе execute — все поля None (паритет).

### psql

- Тексты и маркеры — **байт-в-байт** паритет с _psql.py (контракт
  оператора, тесты сверяют строки): `PSQL_NOT_FOUND_MARKER`,
  `PSQL_SOCKET_MISS_MARKER`, `PSQL_NOT_FOUND_ERROR`,
  `BOTH_TRANSPORTS_NOTE`, `key_not_found_error` («X не найдена»).
- Guard: `read_only_violation` возвращает описание нарушения, найдены
  флаг `-f/--file`, мета-команда `\i` (с вариациями ir/include) или
  write-глагол; `assert_read_only` бросает `ValueError` при сборке
  команды. Регексы переносятся как есть.
- `build_read_command(key)`: ключ по `^[A-Za-z0-9_]+$`, иначе
  ValueError; сокет-попытка с `2>/dev/null`, маркер
  `CASHCONTROL_PSQL_SOCKET_MISS` в stderr, TCP-попытка, третий запуск
  за текстом ошибки (`1>/dev/null`), `printf '%s\n' "$OUT"`.
- `interpret(exit_code, stdout, stderr, key) -> (value, error)`:
  маркер NOT_FOUND в stderr → NOT_FOUND_ERROR; `exit_code != 0` →
  `clean_error` + при SOCKET_MISS добавка «(проверены оба подключения:
  unix-сокет и 127.0.0.1)»; stdout без подстроки «row» (регистронезависимо, квирк 
arrow — портится как есть) → значение;
  иначе «{key} не найдена».
- `clean_error`: маркеры вырезаны, пробелы схлопнуты, обрез 200
  символов с «…», пустой текст → «psql завершился с кодом N».
- Мост: `psql_build_read_command(key) -> str`,
  `psql_interpret(exit_code, stdout, stderr, key) -> (value, error)`,
  ValueError ядра → PyValueError. Маркеры — константы обеих сторон,
  parity-тест в pytest сверяет равенство строк.

## Review Focus

- Ни один переносимый текст не меняется ни на байт (строки оператора).
- Guard-тесты `_psql` переезжают на мост с сохранением смысла
  (запрет `-f`/`\i`/write снимается только осознанно вместе с тестом).
- Probe-скрипт исполняется один раз; неуспех execute не должен ронять
  секцию (все поля None, log_collect_error как раньше). Счётчик
  вызовов: по одному execute на коллектор (8 exec → 2).
- cc-info не зависит ни от чего, кроме std (чистые функции; guard —
  ручной сканер, без regex-крейтов).
- Kernel-fallback версии tinycore (нет release.txt) покрывается
  только юнит-тестом скрипта — на живых кассах release.txt есть
  всегда; принято осознанно.
