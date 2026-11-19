# План: интеграция терминала в cc-app

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** кнопка «Терминал» в cc-app открывает отдельное окно SSH-терминала (спайковое ядро cc-termui) для активной кассы.

**Architecture:** логика подключения/цикла из спайкового `termui/src/main.rs` переносится в библиотеку `cc-termui` (`window.rs`, точка входа `open_terminal_window`); спайковый бинарник становится тонкой обёрткой. `cc-app` добавляет кнопку тулбара и открывает окна через реестр `HashMap<ip, Weak>` (одно окно = одна сессия, повторный клик — фокус существующего).

**Tech Stack:** Rust, Slint 1.18, cc-ssh (russh), alacritty_terminal 0.26, fontdue.

**Spec:** `docs/plans/2026-11-19-terminal-integration-design.md`

## Global Constraints

- Сборка/тесты (из `D:\Project\CashControl4\native`): `$env:PATH = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$env:PATH"; cargo +stable-x86_64-pc-windows-gnu build|test --offline -p <crate>`, `$env:CARGO_INCREMENTAL="0"`.
- Живая касса для проверки: host 172.18.105.43, login `tc`, password `DefSR10@_tc210423`.
- Чужие незакоммиченные правки (`native/app/src/keystore.rs`) не трогать и не коммитить.
- Комментарии в коде не добавлять (кроме перенесённых из спайка).
- `native/vt100` не изменять (используется bridge/pyo3).

## Review Focus

- Двойной клик «Терминал» по той же вкладке → второе окно на тот же IP не создаётся, существующее получает фокус. Тест в задаче 3 (реестр окон).
- Отвал сети/PTY в открытом окне → статус «Отключено», паники нет, «Переподключить» работает. Тест в задаче 1 (обработчик PtyEvent::Closed).
- Невалидный IP в ручном вводе → статус ошибки в окне, окно живо, повтор возможен. Тест в задаче 2.
- Закрытие окна во время коннекта → teardown (таймер, PTY, сессия) без паники. Тест в задаче 1.

---

### Task 1: `cc-termui::window` — библиотечное окно терминала

**Files:**
- Create: `native/termui/src/window.rs`
- Modify: `native/termui/src/lib.rs`, `native/termui/src/main.rs`, `native/termui/ui/terminal.slint`

**Interfaces:**
- Consumes: внутренние модули kernel/input/font/screen спайка; `cc_ssh::{SshSession, PtySession, AutoTrustGate, HostKeyGate, EventBus, PtyEvent}`.
- Produces:
  - `pub struct TermParams { pub host: String, pub ssh_port: u16, pub login: String, pub passwords: Vec<String>, pub known_hosts: std::path::PathBuf }`
  - `pub fn open_terminal_window(params: TermParams) -> Result<slint::Weak<TermWindow>, String>` — создаёт окно, подключается, ставит таймер 16 мс; окно само работает после возврата.
  - Свойства окна: `ip: string`, `conn-state: string` («Подключение…», «Подключено», «Отключено»); callback `reconnect()`; slint-обработчик `close_requested` → teardown.
  - Обработку PtyEvent::Closed: `conn-state = "Отключено"`, PTY-слот очищается.

- [ ] **Step 1: Перенести wiring из `main.rs` в `window.rs`**

`open_terminal_window(params)` делает всё, что сейчас делает спайковый `main()` после разбора env: `TermWindow::new()`, tokio-рантайм (поток + `mem::forget`), `SshSession::new(params.host, params.ssh_port, params.login, params.passwords, params.known_hosts, AutoTrustGate, EventBus::new(16), …)` + `pty_open(100, 30, "xterm-256color")`, poll-таймер, клавиатура/мышь/скролл/resize, paste-функции. Из спайка остаётся только: разбор env → `open_terminal_window` → `slint::run_event_loop()`.

- [ ] **Step 2: Добавить `close_requested` и teardown**

В `ui/terminal.slint`: `close_requested() => { root.closing(); return accept; }`, callback `closing()`. В `window.rs`: teardown — остановить таймер, `pty.close()`, `session.disconnect()` (в tokio-потоке), отвязать слабые ссылки. Исполнителю: подпись teardown — `fn teardown(state: &TerminalState)`, поля состояния — как в спайковом `main()`.

- [ ] **Step 3: Обработать PtyEvent::Closed**

В poll-цикле: `PtyEvent::Closed { .. }` → `set_conn_state("Отключено")`, очистить pty-слот, НЕ закрывать окно (кнопка «Переподключить» живёт).

- [ ] **Step 4: Собрать и прогнать тесты спайка**

Run: `cargo +stable-x86_64-pc-windows-gnu test --offline -p cc-termui && cargo +stable-x86_64-pc-windows-gnu build --offline -p cc-termui`
Expected: 18 passed; binary собирается.

- [ ] **Step 5: Проверить спайк на живой кассе**

Run: `$env:TERMUI_HOST="172.18.105.43"; $env:TERMUI_PORT="22"; $env:TERMUI_LOGIN="tc"; $env:TERMUI_PASS="DefSR10@_tc210423"; native\target\debug\termui.exe` (из корня `CashControl4` — путь экзешника подставить фактический).
Expected: окно открывается, подключается, ввод/вывод работают. Закрытие окна — без паники в консоли.

- [ ] **Step 6: Commit**

```bash
git add native/termui
git commit -m "refactor(termui): библиотечное окно терминала (open_terminal_window)"
```

### Task 2: Ручной ввод IP и переподключение в окне

**Files:**
- Modify: `native/termui/ui/terminal.slint`, `native/termui/src/window.rs`

**Interfaces:**
- Consumes: `open_terminal_window` из задачи 1; teardown из задачи 1.
- Produces: callback `connect-to(string)` — отключает текущую сессию (teardown), запускает подключение к новому IP; свойство `ip` обновляется. Кнопка «Переподключить» в статус-баре вызывает `reconnect()` → тот же путь (teardown + подключение к текущему `ip`).

- [ ] **Step 1: Добавить в статус-бар поле IP и кнопку**

`TextInput` (placeholder «IP кассы») + кнопка «Подключить» + кнопка «Переподключить» слева от статуса. Компактно: высота статус-бара не растёт.

- [ ] **Step 2: Реализовать `connect-to` и `reconnect`**

Обе ветки: teardown текущего соединения (если есть) → подключение к `params`-подобному набору с новым host. Отдельная функция `fn connect(state: &Rc<TerminalShared>, host: &str)` — единый путь для первичного подключения, переподключения и смены IP.

- [ ] **Step 3: Прогнать тесты и сборку**

Run: `cargo +stable-x86_64-pc-windows-gnu test --offline -p cc-termui`
Expected: 18 passed (GUI-ветки тестами не покрываются — проверка в задаче 4).

- [ ] **Step 4: Commit**

```bash
git add native/termui
git commit -m "feat(termui): ручной ввод IP и переподключение в окне"
```

### Task 3: Кнопка «Терминал» в cc-app

**Files:**
- Modify: `native/app/Cargo.toml`, `native/app/src/main.rs`, `native/app/ui/main.slint`

**Interfaces:**
- Consumes: `cc_termui::{TermParams, open_terminal_window}`; `APP` (cfg.connection: ssh_login/ssh_port, passwords, paths::known_hosts_file()).
- Produces: действие тулбара `"terminal"`; реестр окон `TERMINALS: RefCell<HashMap<String, slint::Weak<cc_termui::TermWindow>>>` — повторный вызов для открытого IP: `upgrade()` + `window.show()` (фокус), нового — открытие.

- [ ] **Step 1: Зависимость и кнопка**

`native/app/Cargo.toml`: `cc-termui = { path = "../termui" }`. В `main.slint` в список тулбара после `{ id: "ssh", … }` добавить `{ id: "terminal", icon: "console", label: "Терминал" }`; в `legend-a` добавить `{ key: "Shift+T", text: "Терминал" }`; в обработчике клавиш рядом с `k == "s"` — `k == "T" || k == "е"` (Shift+T даёт заглавную; русская раскладка — «Е»).

- [ ] **Step 2: Обработчик действия**

В `match` действий (рядом с `"ssh"`): `"terminal" => { let ip = active_ip(&ui); if !ip.is_empty() { open_terminal(&ui, &ip); } }`. Функция `open_terminal` по образцу `open_db_viewer` (main.rs:1901): креды из `APP` (`cfg.connection.ssh_login/ssh_port`, `passwords`), `known_hosts = paths::known_hosts_file()`, `cc_termui::open_terminal_window(...)`; реестр TERMINALS; при ошибке — `notify(&ui, "!", …)`.

- [ ] **Step 3: Импорт UI-файла терминала в сборку cc-app**

Slint-компиляция: `cc-termui` компилирует свой `ui/terminal.slint` в своей build.rs — cc-app получает тип `cc_termui::TermWindow` из библиотеки, импорт в slint cc-app не нужен (окно создаётся из Rust). Проверить сборкой.

- [ ] **Step 4: Сборка и тесты cc-app**

Run: `cargo +stable-x86_64-pc-windows-gnu test --offline -p cc-app && cargo +stable-x86_64-pc-windows-gnu build --offline -p cc-app`
Expected: все тесты cc-app зелёные, бинарь собирается.

- [ ] **Step 5: Commit**

```bash
git add native/app/Cargo.toml native/app/Cargo.lock native/app/src/main.rs native/app/ui/main.slint
git commit -m "feat(app): кнопка «Терминал» — окно SSH-терминала cc-termui"
```

### Task 4: Живая проверка

**Files:** (нет изменений)

- [ ] **Step 1: Проверка на живой кассе**

Запустить cc-app, открыть вкладку 172.18.105.43, нажать «Терминал». Проверить: подключение, ввод/вывод, выделение мышью, Ctrl+C/Ctrl+V, ПКМ-вставка, «Переподключить», смена IP вручную, закрытие окна без паники, повторный клик «Терминал» — фокус существующего окна.

- [ ] **Step 2: Коммит оставшихся правок (если появились) и отчёт**

Сообщить пользователю результат; при правках — коммит `fix(termui): правки по живой проверке`.
