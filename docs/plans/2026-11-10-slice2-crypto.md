# План куска 2: крипта — DPAPI в ядре

Дата: 2026-11-10
Спека: docs/specs/2026-11-10-slice2-crypto-dpapi.md
Ветка: slice2-crypto

## Глобальные ограничения

- Живая проверка только 172.18.105.97, только чтение; пароли профиля
  не перепечатывать.
- Исполнение нативное; субагент — только на проверку плана.
- Коммиты после каждой задачи; ruff `src tests` перед коммитом.
- Toolchain GNU (см. AGENTS.md «CashControl4: гибридное ядро»):
  `cargo +stable-x86_64-pc-windows-gnu` с self-contained PATH
  (`...\bin\self-contained` первым в PATH), для bridge —
  `PYO3_PYTHON`. Без этого dlltool падает на windows-sys.

### Задача 1: крейт cc-crypto (DPAPI)

- Consumes: windows-sys (прямая зависимость крейта, фичи
  `Win32_Security_Cryptography`, `Win32_System_Memory`,
  `Win32_Foundation`).
- Produces: `native/core/crypto` — crate cc-crypto в workspace.

- [ ] **Шаг 0:** крейт в `[workspace] members` (`native/Cargo.toml`),
  зависимости + фичи в `crypto/Cargo.toml`.
- [ ] **Шаг 1:** failing-тесты в `crypto/tests.rs` (windows):
  round-trip protect→unprotect; неверная энтропия → None; мусорный
  блоб → None; блоб 1 МБ → round-trip.
- [ ] **Шаг 2:** убедиться, что падает (нет реализации).
- [ ] **Шаг 3:** реализация: CryptoError (thiserror), вызовы
  CryptProtectData/CryptUnprotectData через windows-sys;
  `CRYPT_INTEGER_BLOB` готовый из windows-sys; `dwFlags = 0`;
  `szDataDescr` — UTF-16 «CashControl» с нулём; `ppszDataDescr` —
  null_mut (утечку _3 не копируем); LocalFree; дефолтной энтропии в
  ядре НЕТ — мост подставляет.
- [ ] **Шаг 4:** `cargo +stable-x86_64-pc-windows-gnu test -p cc-crypto`
  (с self-contained PATH) зелёный.
- [ ] **Шаг 5:** коммит `feat(core): cc-crypto crate with DPAPI pair`.

### Задача 2: мост cashcore

- Consumes: cc-crypto (Задача 1).
- Produces: `cashcore.dpapi_protect / dpapi_unprotect` + pytest.

- [ ] **Шаг 1:** failing pytest `tests/test_crypto_bridge.py`:
  round-trip; entropy=None → дефолт; неверная энтропия → None;
  кросс-совместимость в обе стороны через субпроцесс с python _3
  (`D:\Project\CashControl_3\.venv\Scripts\python.exe`; скрипту
  `sys.path.insert(0, ...\src)`, блоб — base64 через stdout-пайп, без
  temp-файлов; тест skipif, если venv _3 отсутствует).
- [ ] **Шаг 2:** убедиться, что падает (нет функций моста).
- [ ] **Шаг 3:** реализация в `bridge/src/crypto.rs`:
  `#[pyfunction]` пара, `py.allow_threads` вокруг вызовов, bytes →
  Vec<u8>, возврат PyBytes/None; дефолт энтропии резолвится в мосту.
  Экспорт в lib.rs, проверка версии.
- [ ] **Шаг 4:** pytest зелёный; workspace-тест
  `cargo +stable-x86_64-pc-windows-gnu test` (self-contained PATH).
- [ ] **Шаг 5:** коммит `feat(bridge): dpapi protect/unprotect exports`.

### Задача 3: фасад Python + интеграция

- Consumes: мост (Задача 2).
- Produces: dpapi.py-делегация, обновлённый dist, живая проверка.

- [ ] **Шаг 1:** failing-тест: dpapi.py без ctypes-ветки отвечает за
  делегацию (поставить cashcore в заглушку → dpapi_protect зовёт его;
  наличие dpapi_available).
- [ ] **Шаг 2:** убедиться, что падает.
- [ ] **Шаг 3:** переписать `src/cashcontrol/core/security/dpapi.py`
  на делегацию cashcore: сигнатуры прежние, ленивый импорт моста
  внутри функций, константа `_DPAPI_ENTROPY` сохраняется;
  `dpapi_available` = Windows и мост импортируется (без pyd — False,
  не ImportError).
  Существующие `test_dpapi_ctypes.py` (round-trip, кросс с win32crypt),
  `test_keystore_open_warning.py`, `test_encryption_keyring_recovery.py`
  остаются и после делегации работают как интеграционные (pyd обязателен).
- [ ] **Шаг 4:** полный pytest зелёный (keystore-тесты проходят на
  делегации), ruff чист.
- [ ] **Шаг 5:** build_dist: pyd пересобран и попадает в dist.
- [ ] **Шаг 6:** живая проверка: v4 стартует, существующий
  .keystore (DPAPI-блоб от _3) расшифровывается, пароли профиля
  видны; НИЧЕГО не перезаписывать.
- [ ] **Шаг 7:** коммит `feat: dpapi facade delegates to cashcore`,
  merge slice2-crypto в master, запись в AGENTS.md (уроки куска).

## Review Focus

- Совпадение сигнатур фасада с _3 (вызовы encryption.py не меняются).
- Отсутствие ctypes-импорта в dpapi.py после делегации.
- Проверка, что v4 при живой проверке не создаёт НОВЫЙ .keystore
  (только читает существующий).
- Отсутствие копий ключей/паролей в логах.
