# Slice 12 «Касса читается» — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Slint-окно из спайка подключается к реальным кассам через крейты ядра: SSH-сессии, TOFU, ping-статусы, инфопанель с настоящими данными; конфиг/сессии — те же файлы, что у питона.

**Architecture:** бинарный крейт `native/app` (переименованный спайк). Поток на вкладку с локальным tokio-рантаймом (russh в `cc-ssh` асинхронный), события в UI через `slint::invoke_from_event_loop`. Сбор инфы — батчи `cc-info` + порты питоновских парсеров.

**Tech Stack:** Rust (stable-x86_64-pc-windows-gnu), slint 1.18, cc-ssh/cc-info/cc-crypto, serde/serde_json, std threads + локальные tokio-рантаймы.

**Spec:** `docs/specs/2026-11-12-slice12-slint-session-design.md` (читать вместе с планом; там решения: settings.json только чтение, первая настройка вне среза).

## Global Constraints

- Toolchain: `cargo +stable-x86_64-pc-windows-gnu`; PATH prefix `$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained`; сборка из `native\`, флаг `--offline`.
- Новые внешние crate-зависимости: только serde/serde_json (в кэше cargo) и tokio (зависимость cc-ssh, уже в кэше). Остальное — workspace-крейты.
- Запись на кассу запрещена: shell — cat/grep/uname-класс; psql — только `cc_info::psql`.
- `settings.json` только читается; `sessions.json` читается и пишется атомарно (tmp+replace).
- Форматы совместимы с питоном: имена полей 1:1, неизвестные поля JSON игнорируются.
- Контракты UI не менять: `CashTab {ip, status}`, `InfoRow {label, value, style}`, `HistoryEntry`, колбэки `action/add-tab-requested/close-tab-requested/rename-tab-requested/tab-selected/open-link/vnc-click`.
- Живая касса .97 — только чтение; пароли в `C:\Users\Mihailp\AppData\Local\Temp\opencode\cc4_ssh_pass.txt`.

---

### Task 1: Крейт `native/app` (переименование спайка)

**Files:**
- Modify: `native/Cargo.toml` (workspace members)
- Create: `native/app/` (из `native/spike-slint/` через `git mv`)
- Modify: `native/app/Cargo.toml`

**Interfaces:**
- Produces: workspace-член `app`, package/bin `cc-app`. Сборка: `cargo +stable-x86_64-pc-windows-gnu build --offline -p cc-app` из `native\`.

- [ ] **Step 1:** `git mv native/spike-slint native/app`; в `native/Cargo.toml` заменить член `"spike-slint"` на `"app"`.
- [ ] **Step 2:** `native/app/Cargo.toml`:

```toml
[package]
name = "cc-app"
version.workspace = true
edition.workspace = true

[dependencies]
slint = "1.18"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
cc-ssh = { path = "../ssh" }
cc-info = { path = "../info" }
cc-crypto = { path = "../crypto" }
tokio = { version = "1", features = ["rt", "time", "macros"] }

[build-dependencies]
slint-build = "1.18"
```

- [ ] **Step 3:** сборка `cargo +stable-x86_64-pc-windows-gnu build --offline -p cc-app` → `Finished`.
- [ ] **Step 4:** Commit: `slice12: rename spike-slint crate to cc-app`.

---

### Task 2: `paths.rs` — рабочие пути

**Files:**
- Create: `native/app/src/paths.rs`
- Modify: `native/app/src/main.rs` (`mod paths;`)

**Interfaces:**
- Produces: `pub fn app_root() -> PathBuf` (dist: exe-рядом есть `version.txt`+`runtime/`; dev: вверх до `pyproject.toml`), `pub fn data_dir() -> PathBuf` (создаёт каталог), `pub fn config_file()/sessions_file()/keystore_file()/usb_mapping_file() -> PathBuf` (имена как `path_resolver.py:154-162`).

- [ ] **Step 1: Тесты**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dev_root_found() {
        let root = app_root();
        assert!(root.join("pyproject.toml").exists() || root.join("version.txt").exists(), "root={root:?}");
    }
    #[test]
    fn file_names() {
        assert_eq!(config_file().file_name().unwrap(), "settings.json");
        assert_eq!(sessions_file().file_name().unwrap(), "sessions.json");
        assert_eq!(keystore_file().file_name().unwrap(), ".keystore");
        assert_eq!(usb_mapping_file().file_name().unwrap(), "usb_id_mapping.json");
    }
}
```

Run: `cargo +stable-x86_64-pc-windows-gnu test --offline -p cc-app` → FAIL.

- [ ] **Step 2: Реализация**

```rust
use std::path::{Path, PathBuf};

fn find_ancestor(start: &Path, marker: &str) -> Option<PathBuf> {
    start.ancestors().find(|p| p.join(marker).exists()).map(Into::into)
}

pub fn app_root() -> PathBuf {
    let exe_dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    if exe_dir.join("version.txt").exists() && exe_dir.join("runtime").exists() {
        return exe_dir; // dist-раскладка
    }
    find_ancestor(&exe_dir, "pyproject.toml")
        .or_else(|| find_ancestor(&std::env::current_dir().unwrap(), "pyproject.toml"))
        .expect("app root not found")
}

pub fn data_dir() -> PathBuf {
    let d = app_root().join("data");
    std::fs::create_dir_all(&d).unwrap();
    d
}
pub fn config_file() -> PathBuf { data_dir().join("settings.json") }
pub fn sessions_file() -> PathBuf { data_dir().join("sessions.json") }
pub fn keystore_file() -> PathBuf { data_dir().join(".keystore") }
pub fn usb_mapping_file() -> PathBuf { data_dir().join("usb_id_mapping.json") }
```

- [ ] **Step 3:** тесты PASS; Commit: `slice12: paths resolution (dev/dist parity)`.

---

### Task 3: `keystore.rs` — master key и пароли

**Files:**
- Create: `native/app/src/keystore.rs`

**Interfaces:**
- Consumes: `cc_crypto::dpapi_unprotect`, `cc_crypto::fernet::Fernet`, `paths::keystore_file()`.
- Produces: `pub fn load_master_key() -> Result<String, String>` (DPAPI-blob → legacy plaintext; keyring не портируем); `pub fn decrypt_passwords(tokens: &[String], key: &str) -> Vec<String>` (сбойные токены пропускаются).

- [ ] **Step 0 (обязательно до кода):** прочитать `src/cashcontrol/core/security/dpapi.py:10-45` — фактическую `_DPAPI_ENTROPY` (питон зовёт `dpapi_unprotect(raw)` с дефолтом). Использовать её константное значение, а не `b"CashControl.keystore.v1"`.
- [ ] **Step 1: Тесты**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_decrypt() {
        let key = cc_crypto::fernet::Fernet::generate_key();
        let f = cc_crypto::fernet::Fernet::new(&key).unwrap();
        let token = f.encrypt(b"secret-pass");
        let blob = cc_crypto::dpapi_protect(key.as_bytes(), ENTROPY).unwrap();
        assert_eq!(cc_crypto::dpapi_unprotect(&blob, ENTROPY).unwrap(), key.as_bytes());
        assert_eq!(decrypt_passwords(&[token], &key), vec!["secret-pass".to_string()]);
    }
    #[test]
    fn bad_token_skipped() {
        let key = cc_crypto::fernet::Fernet::generate_key();
        assert!(decrypt_passwords(&["garbage".into()], &key).is_empty());
    }
    #[test]
    #[ignore] // живой keystore машины разработчика
    fn real_keystore_decrypts() {
        let key = load_master_key().expect("master key");
        let cfg = std::fs::read_to_string(crate::paths::config_file()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&cfg).unwrap();
        let tokens: Vec<String> = v["connection"]["ssh_passwords_encrypted"]
            .as_array().unwrap().iter().map(|x| x.as_str().unwrap().into()).collect();
        assert!(!decrypt_passwords(&tokens, &key).is_empty());
    }
}
```

- [ ] **Step 2: Реализация**

```rust
pub const ENTROPY: &[u8] = /* фактическая из dpapi.py */;

pub fn load_master_key() -> Result<String, String> {
    let raw = std::fs::read(crate::paths::keystore_file()).map_err(|e| e.to_string())?;
    if let Some(k) = cc_crypto::dpapi_unprotect(&raw, ENTROPY) { return validate(k); }
    validate(raw) // legacy plaintext
}

fn validate(key: Vec<u8>) -> Result<String, String> {
    let key = String::from_utf8(key).map_err(|e| e.to_string())?;
    cc_crypto::fernet::Fernet::new(&key).map(|_| key).map_err(|e| format!("corrupt keystore: {e:?}"))
}

pub fn decrypt_passwords(tokens: &[String], key: &str) -> Vec<String> {
    let Ok(f) = cc_crypto::fernet::Fernet::new(key) else { return vec![] };
    tokens.iter().filter_map(|t| f.decrypt(t).ok().and_then(|b| String::from_utf8(b).ok())).collect()
}
```

- [ ] **Step 3:** тесты PASS; живой тест `cargo ... test -p cc-app keystore -- --ignored` PASS на машине разработчика.
- [ ] **Step 4:** Commit: `slice12: keystore + fernet password decryption (read-only)`.

---

### Task 4: `config.rs` — чтение settings.json

**Files:**
- Create: `native/app/src/config.rs`

**Interfaces:**
- Produces: `#[derive(Deserialize, Default)] pub struct Settings { general, connection, programs }`, поля 1:1 с `config_manager.py`:
  - `GeneralSettings { max_tabs: i32=10, info_cache_ttl: i64=300 }`
  - `ConnectionSettings { ssh_login: String="tc", ssh_passwords_encrypted: Vec<String>, ssh_port: u16=22, db_login: String="postgres", db_passwords_encrypted: Vec<String>, db_port: u16=5432, vnc_port: u16=5900, timeout: f64=10.0, ping_interval: f64=5.0, connect_timeout: f64=15.0, ssh_confirm_first_key: bool=true }`
  - `ProgramsSettings { ssh_client_path: Option<String>, vnc_client_path: Option<String>, winscp_path: Option<String>, db_client_path: Option<String>, db_args_template: String="-h {host} -p {db_port} -U {db_login}" }`
  - `pub fn load() -> Settings` — файла нет/битый → default (питон-поведение).

- [ ] **Step 1: Тесты**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = r#"{"general":{"max_tabs":10,"theme":"dark"},
        "connection":{"ssh_login":"tc","ssh_port":22,"unknown_field":1},
        "future_section":{"x":1}}"#;
    #[test]
    fn parses_known_ignores_unknown() {
        let s: Settings = serde_json::from_str(SAMPLE).unwrap();
        assert_eq!(s.connection.ssh_login, "tc");
        assert_eq!(s.connection.ssh_port, 22);
        assert_eq!(s.general.max_tabs, 10);
    }
    #[test]
    fn defaults_on_garbage() {
        let s: Settings = serde_json::from_str("{oops").unwrap_or_default();
        assert_eq!(s.connection.ssh_port, 22);
    }
}
```

- [ ] **Step 2: Реализация** — serde игнорирует unknown по умолчанию; на каждом поле `#[serde(default)]` (на структурах секций — на контейнере). `load()`:

```rust
pub fn load() -> Settings {
    std::fs::read_to_string(crate::paths::config_file()).ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}
```

- [ ] **Step 3:** PASS; Commit: `slice12: settings.json read-only serde mirror`.

---

### Task 5: `sessions.rs` — список вкладок

**Files:**
- Create: `native/app/src/sessions.rs`

**Interfaces:**
- Produces: `pub fn load() -> Vec<String>`, `pub fn save(ips: &[String]) -> Result<(), String>` (атомарно: `sessions.json.<pid>.tmp` → rename; паритет `session_manager.py`).

- [ ] **Step 1: Тесты** — `load_from/save_to(file: &Path, …)` с путём-параметром: roundtrip; битый файл → пусто.

```rust
pub fn load_from(file: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(file).ok()
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
        .unwrap_or_default()
}
pub fn save_to(file: &std::path::Path, ips: &[String]) -> Result<(), String> {
    let tmp = file.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(ips).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())
}
```

- [ ] **Step 2:** PASS; Commit: `slice12: sessions.json load/save (atomic)`.

### Task 6: `registry.rs` — типы касс и register-modules.xml

**Files:**
- Create: `native/app/src/registry.rs`

**Interfaces:**
- Consumes: сырцовый XML строкой.
- Produces:
  - `pub fn resolve_cash_type(xml: &str) -> Option<&'static str>` — `"pos"|"sco"|"sco3"|"touch"`.
  - `pub fn extract_sw_version(xml: &str) -> Option<String>` — атрибут `productVersion`.
  - Реестр захардкожен (паритет `bundled/*.toml`): pos[pos], sco[sco,selfcheckout,self_checkout], sco3[sco3,sco_v3,scov3], touch[touch]. Алгоритм `xml_keywords` (`strategies/__init__.py:33-66`): значения атрибутов корня + тексты элементов; точный resolve по id/алиасам, затем substring (`match_substring`).

- [ ] **Step 1: Тесты**

```rust
#[test] fn detects_pos() {
    let xml = r#"<modules productVersion="10.5.1.8"><module name="pos"/></modules>"#;
    assert_eq!(resolve_cash_type(xml), Some("pos"));
    assert_eq!(extract_sw_version(xml).as_deref(), Some("10.5.1.8"));
}
#[test] fn detects_sco_v3_substring() {
    let xml = r#"<modules><module name="sco_v3_core"/><module name="pos"/></modules>"#;
    assert_eq!(resolve_cash_type(xml), Some("sco3"));
}
#[test] fn unknown_on_garbage() { assert_eq!(resolve_cash_type("<broken"), None); }
```

XML парсим ручным сканером атрибутов/тегов (quick-xml в кэше нет; XML плоский). Живая сверка с реальным файлом — Task 10.
- [ ] **Step 2:** FAIL → реализация → PASS; Commit: `slice12: cash type registry + modules xml parser`.

---

### Task 7: `collect.rs` — сбор инфы и карточки

**Files:**
- Create: `native/app/src/collect.rs`

**Interfaces:**
- Consumes: `cc_ssh::SshSession` (`shell_run(cmd, Option<Duration>) -> ShellRunResult{stdout, exit_code, ..}`), `cc_info::probe::{script,parse}`, `cc_info::batch::hw_script`, `registry::*`, `paths::usb_mapping_file()`.
- Produces:
  - `pub struct UiRow { label: String, value: String, style: &'static str }` (normal|link|muted|warning)
  - `pub struct SessionInfo { cash_type: Option<&'static str>, cards: Vec<(String, Vec<UiRow>)> }` — порядок: Касса, Оборудование, Прочее.
  - `pub fn collect_all(ssh: &SshSession, cfg: &ConnectionSettings, usb: &UsbMap) -> SessionInfo` (blocking; async-вызовы cc-ssh через `block_on` на локальном рантайме потока).
  - `pub struct UsbMap` + `pub fn load_usb_map() -> UsbMap` (формат `_usb_mapper.py:1-19`; файла нет → пустая).

- [ ] **Step 0:** прочитать питон-коллекторы и перенести ФОРМАТЫ СТРОК дословно (em-dash «— подключено» и т.п.): `collectors/keyboard.py`, `customer_display.py`, `barcode_scanner.py`, `collectors/internal/bank_terminal.py`, `internal/loymax.py`, `internal/qrid.py`. Фикстуры правим под питон, не наоборот.
- [ ] **Step 1: Тесты парсеров (без сети)**

```rust
#[test] fn keyboard_row() {
    let xml = r#"<keyboard layout="QWERTY"/>"#;
    assert_eq!(keyboard_row(xml).value, "QWERTY клавиатура");
}
#[test] fn display_row() {
    let xml = r#"<display port="COM2" model="Штрих-Т"/>"#;
    assert_eq!(display_row(xml).value, "COM2 (Штрих-Т)");
}
#[test] fn scanner_row_connected() {
    let xml = r#"<scanner port="/dev/usbSV05e0P1701"/>"#;
    let mut map = UsbMap::default();
    map.names.insert("/dev/usbSV05e0P1701".into(), "Zebra DS2208/DS9308".into());
    let row = scanner_row(xml, &map, &["05e0:1701".to_string()]);
    assert_eq!(row.value, "Zebra DS2208/DS9308 (COM-USB) — подключено");
    assert_eq!(row.style, "link");
}
#[test] fn pinpad_row() {
    let ini = "EnableUSB=1\nPort=COM9\n";
    assert_eq!(pinpad_row(ini).value, "COM9 (EnableUSB)");
}
#[test] fn dns_row() {
    let conf = "nameserver 172.18.0.202\nnameserver 77.88.8.8\n";
    assert_eq!(dns_row(conf).value, "172.18.0.202, 77.88.8.8");
}
```

- [ ] **Step 2: Реализация парсеров → PASS** — маленькие функции над строкой; атрибуты тега вынимаются сканером.
- [ ] **Step 3: `collect_all`** — три execute: (а) `probe::script()`, (б) `batch::hw_script()`, (в) добор-батч по образцу `batch.rs` с маркерами `===CC4APP:<key>===`: register-modules.xml, pinpad.ini (`/home/tc/storage/crystal-cash/config/pinpad.ini` — путь сверить с `bank_terminal.py`), loymax.properties, bank-gazprom_sbp-config.xml, /etc/resolv.conf. Секции карточек: Касса = тип+версия+CPU/ОС из probe; Оборудование = ФР/Дисплей/Клавиатура/Банк/Сканеры; Прочее = DNS/Loymax/QRID.
- [ ] **Step 4:** PASS; Commit: `slice12: info collection pipeline`.

---

### Task 8: `session.rs` — сессия вкладки

**Files:**
- Create: `native/app/src/session.rs`
- Modify: `native/app/ui/main.slint` — HostKey-оверлей: свойства `hostkey-fingerprint: string`, `hostkey-visible: bool`, колбэк `hostkey-answer(bool)`; fingerprint моноширинно, кнопки Доверить/Отклонить.
- Modify: `native/app/src/main.rs` — заглушка `hostkey-answer`.

**Interfaces:**
- Consumes: `cc_ssh::{SshSession, KnownHosts, HostKeyGate, HostKeyDecision, GateVerdict}`, `config::ConnectionSettings`, `keystore::decrypt_passwords`, `collect::collect_all`.
- Produces:
  - `pub enum TabEvent { Status(&'static str), Info(collect::SessionInfo), HostKey { fingerprint: String, algorithm: String, bits: u32, reply: std::sync::mpsc::Sender<bool> } }`
  - `pub struct TabSession` + `pub fn spawn_tab(host: String, cfg: ConnectionSettings, key: Option<String>, known_hosts: PathBuf, confirm_first_key: bool, stop: Receiver<()>) -> (TabSession, Receiver<TabEvent>)`.
  - `struct UiGate` — `impl HostKeyGate`: на `FirstUse` при `confirm_first_key=true` шлёт `TabEvent::HostKey` и блокируется на reply-канале; иначе AutoTrust (`GateVerdict::Accept`/`ForgetAndAccept` по паритету `native/ssh/src/session.rs:163-180`).

- [ ] **Step 1: Чистая функция статуса + тест**

```rust
pub fn status_after_ping(current: &str, alive: bool) -> &'static str {
    match (current, alive) { ("connecting", true) => "online", (_, false) => "offline", (_, true) => "online" }
}
```

- [ ] **Step 2: Поток вкладки** — локальный tokio-рантайм; `SshSession::new(host, port, login, passwords, known_hosts_path, Arc::new(UiGate{..}))`; `session.connect().await` (перебор паролей внутри); `collect_all`; ping-цикл `shell_run("true", 5s)` каждые `cfg.ping_interval`; `stop`-канал завершает цикл. События — `std::sync::mpsc::Sender<TabEvent>`.
- [ ] **Step 3:** компиляция + тесты PASS; Commit: `slice12: tab session thread`.

---

### Task 9: `main.rs` — обвязка UI

**Files:**
- Modify: `native/app/src/main.rs`

**Interfaces:**
- Consumes: все модули; колбэки спайка.
- Produces: живое приложение.

- [ ] **Step 1: Состояние приложения**

```rust
struct AppState {
    ui: slint::Weak<CashControlWindow>,
    cards: HashMap<String, Vec<UiRow-by-card>>, // per-tab кэш карточек
    sessions: HashMap<String, TabSession>,
    stop_senders: HashMap<String, std::sync::mpsc::Sender<()>>,
}
```

UI-апдейты из потоков — только `weak.upgrade_in_event_loop(move |ui| …)`.
- [ ] **Step 2: Колбэки** — `add-tab-requested(ip)`: вкладка + `spawn_tab` + поток-читатель `TabEvent` → `upgrade_in_event_loop` (Status → `tabs.set_row_data`, Info → модели `kassa-rows/hardware-rows/other-rows`, HostKey → fingerprint/visible). `tab-selected(i)`: подмена содержимого карточек из per-tab кэша. `close-tab-requested(i)`: stop-канал, remove из модели, `sessions::save` оставшихся. При старте: `sessions::load()` → вкладки (без автоконнекта первых — подключение по выбору вкладки), `config::load()`, `keystore::load_master_key()` один раз.
- [ ] **Step 3: Волна подключения** — `Arc<(Mutex<usize>, Condvar)>`, лимит 3 одновременных коннектов при восстановлении вкладок; остальные ждут condvar.
- [ ] **Step 4:** сборка + запуск вручную: добавить вкладку .97 → вкладка online, карточки заполнены, ping-точка живёт; закрытие вкладки не оставляет потоков (в диспетчере задач потоков у процесса ≤ ожидаемого).
- [ ] **Step 5:** Commit: `slice12: UI wiring (tabs, cards, events, waves)`.

---

### Task 10: Живая сверка и закрытие среза

**Files:**
- Modify: `AGENTS.md` (уроки среза)
- Modify: `docs/specs/2026-11-12-slice12-slint-session-design.md` (статус: реализовано)

- [ ] **Step 1:** на живой .97: карточки Касса/Оборудование/Прочее — сравнить значения с питон-версией (запустить обе на одном хосте, значения совпадают дословно).
- [ ] **Step 2:** TOFU на свежем known_hosts: диалог показывается, fingerprint совпадает с `ssh-keygen -lf` ключа хоста; после Доверить — повторный коннект без диалога.
- [ ] **Step 3:** sessions.json/settings.json не повреждены питоном (открыть питон-версией после запуска Rust — настройки и вкладки на месте).
- [ ] **Step 4:** рендеры окна на 960×640/1280×800 — наложений/обрезов нет (сверка с reference.png).
- [ ] **Step 5:** уроки в AGENTS.md; Commit: `slice12: live verification + docs`; merge в master `--no-ff` (по разрешению пользователя).

