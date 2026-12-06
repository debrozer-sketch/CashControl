# Техническое досье CashControl 4.0 (для независимого архитектурного аудита)

Дата среза: 06.12.2026. Все размеры, строки и времена — фактические замеры по рабочей копии `D:\Project\CashControl4`, версия workspace 4.0.0.

---

## 1. Паспорт проекта и ограничения среды

### 1.1. Платформа и рантайм

| Параметр | Факт |
|---|---|
| Целевая ОС | Windows x64 (10/11); ветки `#[cfg(windows)]` обязательны (DPAPI, clipboard-win, буфер обмена, системные шрифты `C:\Windows\Fonts`) |
| UI-рантайм конечного пользователя | Tauri 2 + системный WebView2 (компонент Windows 10/11); `WebView2Loader.dll` рядом с exe; у cc-dbui отдельный профиль `data/webview_db` |
| Slint-приложения (cc-termui, cc-files, cc-publisher) | Рендер в собственный RGB-буфер, внешних GUI-рантаймов не требуют |
| Внешние зависимости у пользователя | Отсутствуют: SSH, PostgreSQL-клиент, VNC, SHA-256, шрифты (fontdue + системные ttf) — в статике. Опционально используются внешние клиенты (`soft/kitty.exe`, `soft/WinSCP.exe`, `soft/vncviewer_new.exe`) при заданных путях в настройках |
| Портативность | Установка Inno Setup в `%LocalAppData%\Programs\CashControl`; весь state в `data/` рядом с exe; инсталлятор исключает `data/` из перезаписи (`CashControl.iss`, 156 строк) |

### 1.2. Скомпилированные артефакты dist (фактические размеры)

| Файл | Размер |
|---|---|
| `dist/CashControl/CashControl.exe` | 5.87 MB |
| `dist/CashControl/bin/cc-dbui.exe` | 4.34 MB |
| `dist/CashControl/bin/cc-files.exe` | 22.62 MB |
| `dist/CashControl/bin/cc-termui.exe` | 17.97 MB |
| `dist/CashControl/bin/WebView2Loader.dll` + корневой `WebView2Loader.dll` | 0.15 MB каждый |
| `soft/kitty.exe` (опционально) | 0.75 MB |
| `soft/vncviewer_new.exe` (опционально) | 8.49 MB |
| `soft/WinSCP.exe` (опционально) | 22.95 MB |
| Итог `dist/CashControl` (включая `data/`, `collectors/`, `commands/`) | 122.9 MB |

Профиль release Tauri: `opt-level="z"`, `lto=true`, `codegen-units=1`, `strip=true`, `panic="abort"`. Workspace native: `lto="thin"`, `strip="symbols"`.

### 1.3. Тулчейн и сборка

- Rust `stable-x86_64-pc-windows-gnu`; для link/dlltool обязателен self-contained PATH: `rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained` (скопированный `as.exe`) + `tools\w64devkit\w64devkit\bin`.
- Все сборки `cargo build --release --offline` (офлайн-кеш, сеть не нужна).
- Инсталлятор — Inno Setup 6 (`ISCC.exe CashControl.iss`); public-вариант — `/DVariant=public` + feature `public`.

### 1.4. Времена сборки (замерены)

| Таргет | Холодная | Инкрементальная |
|---|---|---|
| `cc-termui + cc-files + cc-publisher` (+deps core/crypto/ssh/db/info/vt100) | **306 с** (cargo clean + build) | termui ~50 с; files ~160 с; вместе ~160 с; publisher ~46 с |
| `cashcontrol-tauri + cc-dbui` (Tauri) | **231 с** (cargo clean + build) | ~95–100 с |
| Инсталлятор ISCC | — | ~17–19 с |

Workspace-крейты `cc-app`, `cc-dbviewer`, `cc-vt100`, `cc-info` в дистрибутив не входят (§5.5).

---

## 2. Карта модулей и метрики кода

Строки — фактические (`Measure-Object -Line`), без `target/`.

### 2.1. Дерево подпроектов

```
D:\Project\CashControl4
├── tauri-ui/                    # главное приложение + cc-dbui + фронтенд
│   ├── src-tauri/               # Rust: lib, cash_ops, db_ops, vnc_ops, term_ops, updater, dbui_main, internal_native
│   │   └── collectors/          # декларативные коллекторы (public/ internal/), TOML
│   └── frontend/                # app.js, index.html, styles.css — единый SPA для всех webview-окон
├── native/                      # Rust workspace (11 крейтов)
│   ├── core/                    # cc-core: RFB/VNC-ядро
│   ├── crypto/                  # cc-crypto: DPAPI + Fernet
│   ├── ssh/                     # cc-ssh: russh-транспорт, PTY, SFTP, SCP
│   ├── db/                      # cc-db: PostgreSQL (tokio-postgres)
│   ├── info/                    # cc-info: чистые функции над SSH (не в dist)
│   ├── vt100/                   # cc-vt100: свой VT-автомат (не в dist)
│   ├── app/                     # cc-app: Slint-монолит прежней архитектуры (не в dist)
│   ├── dbviewer/                # cc-dbviewer: Slint DB-просмотрщик (не в dist)
│   ├── termui/                  # cc-termui: автономный SSH-терминал (Slint)
│   ├── files/                   # cc-files: файловый менеджер (Slint)
│   └── publisher/               # cc-publisher: сборка дистрибутива и публикация
├── cash_types/                  # справочник типов касс (TOML)
├── commands/                    # пользовательские команды (TOML/JSON)
├── scripts/                     # Python-скрипты (2052 строки, вне продукта)
├── dist/CashControl/            # готовый дистрибутив
└── CashControl.iss              # Inno Setup, 156 строк
```

### 2.2. Метрики по модулям

| Модуль | Язык | UI | Транспорт/протоколы | .rs | .slint | .js | .css | .html | Ключевые зависимости |
|---|---|---|---|---|---|---|---|---|---|
| tauri-ui/src-tauri (CashControl + cc-dbui) | Rust | Tauri 2 / WebView2 | SSH, PostgreSQL, RFB, HTTP(S) через curl.exe | 5095 | — | — | — | — | tauri 2, tokio, serde/serde_json, toml, cc-core/cc-db/cc-ssh/cc-crypto (path) |
| tauri-ui/frontend | JS (vanilla ES6), CSS | DOM | Tauri IPC (invoke) + бинарный `tauri::ipc::Response` для кадров VNC | — | — | 4730 | 2855 | 661 | @tauri-apps/api, без фреймворков |
| cc-core (VNC) | Rust | — (lib) | RFB 3.3/3.7/3.8, TCP | 1218 | — | — | — | — | thiserror, tokio |
| cc-crypto | Rust | — | DPAPI, Fernet (AES-128-CBC + HMAC-SHA256) | 304 | — | — | — | — | aes, cbc, hmac, sha2, subtle, base64, windows-sys 0.59 |
| cc-ssh | Rust | — | SSH2 (russh 0.46), SFTP (russh-sftp + собственный RawSftpSession), SCP-1 | 3769 | — | — | — | — | russh, russh-keys, russh-sftp, tokio, tokio-util, async-trait, encoding_rs, zeroize, fs2, sha2, data-encoding |
| cc-db | Rust | — | PostgreSQL wire (tokio-postgres 0.7) | 1103 | — | — | — | — | tokio-postgres (chrono/serde_json/uuid), chrono, zeroize |
| cc-info | Rust | — | SSH exec (батчи) | 643 | — | — | — | — | (нет внешних) |
| cc-vt100 | Rust | — | — | 1639 | — | — | — | — | unicode-normalization |
| cc-app | Rust | Slint 1.18 | SSH, VNC | 6014 | 2853 | — | — | — | slint, cc-ssh, cc-termui, cc-core, cc-info, cc-db, cc-dbviewer, cc-files, cc-crypto, clipboard-win |
| cc-dbviewer | Rust | Slint 1.18 | PostgreSQL | 6674 | 1780 | — | — | — | cc-db, slint, chrono, regex, csv, encoding_rs, rfd, arboard |
| cc-termui | Rust | Slint 1.18 | SSH + PTY | 2692 | 949 | — | — | — | alacritty_terminal 0.26, fontdue 0.9, slint, cc-ssh, cc-crypto, tokio, clipboard-win, zeroize |
| cc-files | Rust | Slint 1.18 | SFTP, SCP-1, shell exec, локальная ФС | 11353 | 2369 | — | — | — | slint, tokio, async-trait, encoding_rs, fontdue, cc-ssh, rfd, arboard, chrono, zeroize |
| cc-publisher | Rust | Slint 1.18 | ФС, curl.exe | 705 | 309 | — | — | — | slint, serde_json, rfd |
| Прочее | TOML/Python | — | — | — | — | — | — | — | collectors 290 строк TOML; scripts/ 2052 строки Python; CashControl.iss 156 строк |

Поставляемый код: ~24 700 строк .rs + 3 627 .slint + 4 730 .js + 2 855 .css + 661 .html.


---

## 3. Архитектура и ключевые узлы

### 3.1. Главное окно CashControl (`tauri-ui/src-tauri` + `frontend/`)

**Оболочка.** Одно окно `main` 1240×780 с `decorations(false)` (`lib.rs:1099`); системная рамка заменена на `#customTitlebar` (`index.html:11-16`): зона драга → `win_start_drag`, кнопки `win_minimize/win_toggle_maximize/win_close`, двойной клик — maximize. Вкладки хостов — фронтендовые: `state.tabs`, `renderTabs()` (`app.js:159`), drag-and-drop, контекстное меню, персистенция `data/sessions.json` через `save_sessions/load_sessions`.

**Командный слой.** ~60 Tauri-команд (`generate_handler!`, `lib.rs:1013-1098`). Группы: сессии/настройки, софт/логи, сбор данных (`collect_cash_info`), пользовательские команды, клавиатура кассы (`kb_*`, `#[cfg(not(feature="public"))]`), встроенный терминал (`term_open/poll/write/resize/close`, `term_ops.rs`, static `TERM_SESSIONS`), файлы (`launch_file_manager`), VNC (`vnc_*`), БД (`db_*`), обновления (`check_and_apply_updates`, `catalog_*`), окна-обёртки (`win_*`).

**Криптография и пароли.** `cc_crypto::dpapi_protect/unprotect` + собственный Fernet. `data/.keystore` — Fernet-ключ под DPAPI, entropy `b"CashControl.keystore.v1"` (`cash_ops.rs:23`; запись ключа `cash_ops.rs:284-326`). Пароли — Fernet-токены `gAAAA...` в `data/settings.json → connection.{ssh,db}_passwords_encrypted`; чтение — `load_conn_cfg` (`cash_ops.rs:213-239`), `load_db_cfg` (`cash_ops.rs:242-272`). Пустой список DB-паролей падает на SSH-пароли. Запись `settings.json` атомарная (tmp → `.bak` → rename), повреждённый файл восстанавливается из `.bak`, битая копия — `settings.json.corrupt.<ts>` (`cash_ops.rs:25-98`). Перебор паролей — внутри `SshSession::new(..., passwords, ..., auth_pause)` и `DbSession::connect(&passwords)`; отдельного PasswordManager-класса нет.

**Опрос хостов.** `collect_cash_info(ip, app_root, data_dir)` (`cash_ops.rs:580-701`): `connect_ssh` → определение типа кассы чтением `register-modules.xml` (`resolve_cash_type_dynamic` по `cash_types/*.toml`, fallback по подстрокам sco3/touch/sco/pos) → декларативные коллекторы → секции и «Проблемы».

**Движок декларативных коллекторов (`collectors/*.toml`).** Формат: `[collector] { id, section, order, cash_types }` + `[[fields]] { key, label, command (shell), fallback, hide_if_empty, hidden, [fields.map] }` + `[[rules]] { key, op, value, target_section, label, message, severity: warning|error, fix_label, fix_command, fix_confirm }`. Операции правил: `== != > < >= <= contains not_contains starts_with ends_with empty not_empty` (`custom_eval_rule_op`, `cash_ops.rs:522`). Загрузка — `load_custom_collector_files` (`cash_ops.rs:478-520`, плоский каталог, skip `_`-префиксов). Исполнение — **один батч-скрипт на весь сбор**: команды склеиваются с маркерами `===CC_F_{i}===`, один `session.exec(20 с)`, разбор по маркерам (`collect_custom_collectors`, `cash_ops.rs:703-938`). Фиксы — `exec_cash_action(ip, "toml:{file}:{idx}")` (`cash_ops.rs:939-1008`). Встроенные: `collectors/public/10_system.toml` (53 строки), `internal/` — 5 файлов, шаблон `_template.toml.example`.

**Пользовательские команды.** `commands/*.toml|*.json`: `[command] {name, description, requires_confirmation}` + `[[steps]]`. `run_user_command` (`cash_ops.rs:1126-1193`): шаги последовательно по 30 с, прерывание по ненулевому exit. Нативные команды (`native:find_cashier|fix_fito|delete_stuck_receipt`) — `internal_native.rs` (201 строка, только без feature `public`). Редактор: `cmd_list_files/cmd_save_file/cmd_delete_file`, защита `_builtin_*`, санитайзинг имени.

**Темы (`data/themes/*.json`).** `CustomThemeDto { id, name, base: light|dark|vice-light|vice-dark, is_light, tokens: HashMap<String,String> }` (`lib.rs:174-181`). При пустом каталоге `ensure_default_themes()` (`lib.rs:183-334`) пишет 4 дефолта. Фронтенд: `applyTheme()` (`app.js:904`) — `data-theme` на `<html>` + инжект CSS-переменных (`--bg-primary`, `--accent`, `--sunset-gradient`, ...); standalone-окна синхронизируются событием `cc-theme-changed`; выбор — `localStorage.cc_theme`.

### 3.2. Встроенный VNC-клиент (`cc-core` + `vnc_ops.rs` + фронтенд)

**Ядро RFB** — `native/core/src/vnc/mod.rs` (662) + `session.rs` (137):
- Handshake: RFB 3.8/3.7/3.3 по minor-версии; аутентификация — **только None (тип 1)**; DES-пароль VNC не реализован (тип 2 → явная ошибка «запустите x11vnc с -nopw»). Лимиты: `MAX_FRAMEBUFFER_PIXELS = 64_000_000`, `MAX_SERVER_TEXT = 1 МБ`.
- Кодировки: запрашиваются ровно три — `Raw (0)`, `CopyRect (1)`, псевдо `NewFBSize (-223)`. Hextile/ZRLE/Tight **не поддерживаются**; неизвестное кодирование → `VncError::Protocol` с журналом последних 8 прямоугольников и hex-дампом 64 байт потока.
- Пиксельные форматы: `Depth { Bpp8 (палитра 256×RGB из SetColormapEntries), Bpp16 (R5G6B5), Bpp32 (depth 24, BGR-порядок) }`; конверсия `convert_raw` → RGBA; смена глубины — `Arc<AtomicU8>`, только на границе кадра.
- ServerCutText: типы сообщений **3 и 6** (расхождение редакций спецификации), заголовок 7 байт после типа; содержимое прочитывается и отбрасывается.
- Pump-модель: reader-task сам запрашивает следующий incremental update по `Ctrl::FrameDone`; writer — `select! biased` (приоритет команд); события — mpsc cap 64, команды — cap 16.

**Слой Tauri** — `vnc_ops.rs` (295/324): static `VNC_SESSIONS: Mutex<HashMap<ip, VncSessionEntry>>`; `FrameBuffer { rgba, pending_patches, full_dirty, dirty, ... }`; `apply_patches` — построчная копия, fast-path при равных stride; очередь патчей >64 → `full_dirty=true`. `poll_frame` — **бинарный** `tauri::ipc::Response`: тег `0` — полный кадр `[0][w][h][rgba]`, тег `1` — инкремент `[1][w][h][count][x][y][w][h][rgba]...`; полный кадр принудительно при площади патчей >55% экрана. Подъём сервера: `ensure_x11vnc` — SSH-exec `nohup x11vnc -forever -shared -bg -nopw -rfbport 5900` с killall; подключение — до 10 попыток с паузой 500 мс.

**Фронтенд** (`app.js`): `applyVncFrameBuffer` (`app.js:1011`); polling через `requestAnimationFrame`, адаптивная частота 16/40/80 мс по idle-стрику; `vnc_poll_state` каждый 15-й тик; неудавшийся инкремент → `vnc_request_full_frame`. Ввод: fit-scale letterbox (`canvasToFbCoords`), мышь битовой маской 1/2/4, колесо — биты 8/16, `KEYSYM_MAP`, режим «только просмотр», скриншот `canvas.toBlob`. Глубина 8/16/32, дефолт 8.

### 3.3. Автономный SSH-терминал (`cc-termui`)

- **Эмуляция**: `alacritty_terminal 0.26` + `vte::ansi::Processor` (обёртка `TermKernel`, `kernel.rs` 582); палитра one-dark, ответы `ColorRequest` на 256 цветов; события через `EventProxy` → `KernelEvent { PtyWrite, Title, ClipboardStore, Bell, Wakeup }`.
- **Рендер**: `screen.rs::render_to_buffer` — собственный растеризатор в `SharedPixelBuffer<Rgb8Pixel>` (fill_rect, draw_glyph с alpha-блендингом, underline/strikeout, курсоры Block/Beam/Underline) → `slint::Image::from_rgb8`. База 100×30, окно +66px на панели.
- **Шрифты**: `fontdue`, перебор `consola.ttf/cour.ttf/lucon.ttf/vgafix.fon`, кэш глифов `HashMap<(char,bold)>`; зум Ctrl +/−/0 (10–28px) с `pty.resize`.
- **Ввод**: `input.rs::encode` — xterm-последовательности (стрелки с модификаторами `\x1b[1;{m}`, F1–F12, Alt→ESC-префикс); распознавание русской раскладки («ы»/«а»/«в»/«м»); Ctrl+C/V + Shift+Insert, bracketed paste `\x1b[200~`; выделение мышью (double=слово, triple=строка), Shift+стрелки — расширение.
- **Скроллбек/поиск**: grid/delta alacritty; `find_matches` — свой скан строк grid, подсветка bg 0xb45309; лог — `dump_all_text()` → `data/logs/term_{host}_{ts}.log` + notepad.
- **Транспорт**: `cc-ssh::SshSession` в отдельном tokio-потоке (4 канала, keepalive 15с, 3 пароля), `pty_open(100,30,"xterm-256color")` → актор `PtySession` (unbounded inbox `PtyCmd {Write/Resize/Close}`, poll-модель, таймер Slint 16 мс). Отключение — `pty.close()` + `ssh.disconnect()` в отдельном треде; закрытие окна — таймер по `is_visible()`.
- **Сниппеты**: `data/ssh_snippets.json` `{id,title,group,command,auto_run}`, плейсхолдер `{{ip}}`, панель Ctrl+Shift+S.
- **Автономный старт**: `main.rs` — env `TERMUI_*`; при пустых `TERMUI_PASSWORDS_JSON/TERMUI_PASS` — `load_fallback_ssh_cfg(data_dir)`: логин/порт из `data/settings.json`, пароли расшифровываются ключом из `data/.keystore`; host по умолчанию пустой (окно ожидания, кнопка «Хосты»); адресная книга `data/hosts.json` (общая с cc-dbui, миграция legacy `db_hosts.json`).

### 3.4. Файловый менеджер (`cc-files`)

- **Модель**: две зоны (`State.zones: [Zone; 2]`), вкладки (`TabState { source, path, view, cursor, selected: BTreeSet, sort, asc, show_hidden, filter, back/fwd }`); сравнение панелей, mirror-path, swap, drag&drop (`pane.rs` 662, `app.rs` 1148).
- **Абстракция ФС**: трейт `FsSource` (async-trait): `list/stat/mkdir/remove/rename/open_read(offset)/open_write(offset,truncate)/set_mtime/chmod/roots/close/is_alive`; потоковое IO — `Pin<Box<dyn AsyncRead/AsyncWrite + Send>>` (`vfs.rs`).
- **Транспорты** (`sftp.rs` 937): приоритет — kernel-SFTP (`cc_ssh::RawSftpSession`, чанки 256 KiB, `RemoteReader/RemoteWriter`); при недоступности SFTP — shell-фолбэк (парсер `ls -la`, `mkdir -p/rm/mv/touch -d @unix/chmod`) и SCP-фолбэк через временные файлы `%TEMP%\cc_scp_*` (`ScpTempReader/Writer`). Ретрай при Disconnected (`with_retry`), gate хост-ключа — `GateBridge` с синхронным диалогом через `spawn_blocking`.
- **Очередь передач** (`queue.rs` 371, `transfer.rs` 742): `JobKind {Copy,Move,Delete}`, `max_parallel` (default 2), конфликты `ConflictPolicy {Ask, Overwrite, Skip, IfNewer, KeepBoth}` через oneshot-тики, рекурсивный скан с checkpoint/паузой, лимит глубины 128.
- **Редактор** (`editor.rs` 605): собственный рендер в RGB-буфер (gutter, подсветка строки/выделения, курсор-палка); подсветка синтаксиса — свой посимвольный раскрасчик `SyntaxKind {Plain, Shell, Json, Xml, Props, Python, Sql}`; кодировки `UTF-8/UTF-8 BOM/Windows-1251/CP866/KOI8-R` через `encoding_rs` + детект BOM; поиск/замена с учётом регистра; Undo/Redo — 100 снапшотов; сессия редактора — скачать → править → залить (`EditSession`).
- **Профили**: `data/files/profiles.json` `{id, name, kind, host, port, user, auth, key_path, start_dir, favorites}` + восстановление сессии; демо-режим `DemoFs` (in-memory).

### 3.5. Автономный DB-просмотрщик (`cc-dbui`)

- Отдельный Tauri-бинарник того же крейта (`[[bin]] cc-dbui`, `dbui_main.rs` 237): свой WebView2-профиль `data/webview_db`, изоляция через `WEBVIEW2_USER_DATA_FOLDER`.
- Драйвер — крейт `cc_db` (`DbSession` на tokio-postgres; `query_full` — колонки+affected; таймаут запроса — `CancelRequest` с сохранением соединения; numeric — собственный base-10000 декодер).
- Кастомное подключение: static `CUSTOM_CONN: Mutex<HashMap<ip,(port,login,пароли)>>` в `db_ops.rs`; пароль не персистится; фолбэк — настройки из `settings.json`.
- Фронтенд (`app.js::mountStandaloneDb`, ~1900 строк): вкладки серверов (`serverTabs` + `createServerCtx`; состояние баз/таблиц/вкладок сохраняется и восстанавливается, при переключении повторный `db_set_connection`); панель подключения с кнопкой «Хосты» из общего `data/hosts.json`; вкладки таблиц/SQL-консоли; Safe Mode (по умолчанию вкл., `localStorage.cc_db_safe_mode`): staged updates/deletes + коммит батчем; FK-навигация (`db_foreign_keys` по `pg_constraint`); пагинация 100/200/500/ALL/last-50; WHERE-бар; фильтр строк; CSV-экспорт; SQL-сниппеты с `{{param}}` (`localStorage.cc_db_sql_snippets`).
- Общая адресная книга: `data/hosts.json` — `[{ip, db_port, db_login, (ssh-поля зарезервированы)}]`, миграция из `db_hosts.json`, лимит 20.

### 3.6. Обновления и каталог (`updater.rs` + `cc-publisher`)

**Формат `manifest.json`**: `{ release_id, version, changelog, modules: { "<относительный путь в dist>": { version, target, sha256, size, hot_reload, url } } }`.

**Формат `catalog.json`**: `{ items: [ { id, kind (collectors|commands|cash_types|themes), name, description, author, version, tags, install_path, sha256, url } ] }`.

**Клиент обновлений** (`updater.rs` 395):
- SHA-256 — **собственная реализация** (`sha256_hex`, таблица K, тест на эталоне `"abc"`).
- Скачивание: `http(s)` через внешний `curl.exe -fsSL -m 60`; иначе файл/UNC.
- `safe_join_under` — запрет `..`/абсолютных путей.
- Подмена работающих бинарников на Windows: rename запертого exe в `*.exe.old` (разрешён ОС при открытом файле) → запись нового на его место → статус `core_restart`; удаление `.old` и перенос `data/updates/pending/*` → `bin/` при следующем старте (`apply_pending_modules`, вызов до поднятия окон). `hot_reload=true`-модули — через `*.bak` + fallback в pending.
- Уведомление: `data/seen_update.txt` (последний release_id) → событие `cc-update-notice`.
- Откат версии на клиенте отсутствует — серверный, через снапшоты publisher.

**Издатель** (`native/publisher/src/main.rs`, 702 строки): конфиг `cc_publisher.json`; `build_and_publish` — 5 шагов: (1) cargo build cc-termui+cc-files; (2) cargo build tauri; (3) `prepare_dist` (exe/dll/коллекторы/команды/cash_types/soft с фильтрами); (4) два инсталлятора Inno (обычный + `/DVariant=public` с очисткой internal-коллекторов); (5) публикация: diff с прошлым `upd/manifest.json`, копирование изменённых файлов в `upd/<rel>` + снапшот `upd/history/{release_id}/`, генерация полного `manifest.json` (`release_id = "{ver}-{unix_ts}"`). Откат — `on_rollback_release`: снапшот-манифест поверх текущего + копирование файлов. Каталог — `scan_catalog`, метаданные из JSON-полей или комментариев `# @name:` и т.п.

---

## 4. Межпроцессное взаимодействие и хранение данных

### 4.1. Запуск дочерних модулей

Все спавны — `CREATE_NO_WINDOW (0x08000000)` (`spawn_no_window`, `cash_ops.rs:5`); поиск бинарника: каталог exe → `<root>\bin\` → `<root>` → `native/target/release`. Передача параметров — **только env-переменные** (argv с паролями не используются):

| Утилита | Env |
|---|---|
| cc-termui | `TERMUI_HOST, TERMUI_PORT, TERMUI_LOGIN, TERMUI_PASS, TERMUI_PASSWORDS_JSON, TERMUI_KNOWN_HOSTS, TERMUI_THEME` |
| cc-files | `CC_FILES_DATA_DIR, CC_FILES_HOST, CC_FILES_PORT, CC_FILES_LOGIN, CC_FILES_PASS, CC_FILES_START_DIR, CC_FILES_THEME` |
| cc-dbui | `DBUI_IP, DBUI_THEME, DBUI_DATA_DIR` (пароли берёт сам из `settings.json` / `CUSTOM_CONN`) |

Внешние клиенты: kitty/putty (`-ssh user@ip -P port -pw ... -hostkey fp`, fingerprint в формате WinSCP из known_hosts), WinSCP (URL с percent-encoding + `/hostkey`; 6.x — пароль через temp-файл `/passwordsfromfiles`), VNC-клиенты (`-host= -port=`). При отсутствии утилиты — fallback на встроенные webview-окна того же `index.html` (`__CC_INIT__.view`).

### 4.2. Общие файлы `data/`

| Файл | Писатели/читатели | Содержимое |
|---|---|---|
| `settings.json` (+`.bak`) | CashControl (R/W); cc-termui, cc-dbui (R) | `connection.*` (логины, порты, Fernet-токены), `programs.*`, `wizard_completed` |
| `.keystore` | CashControl (R/W); cc-termui, cc-files, cc-dbui (R) | Fernet-ключ под DPAPI, entropy `CashControl.keystore.v1` |
| `hosts.json` | cc-dbui (R/W), cc-termui (R/W) | общая адресная книга `[{ip, db_port, db_login}]`, лимит 20/50 |
| `known_hosts` | CashControl, cc-termui, cc-files (R/W) | OpenSSH-формат, межпроцессный lock через sidecar `.lock` |
| `sessions.json` | CashControl | список вкладок (IP) |
| `ssh_snippets.json` | cc-termui | сниппеты терминала |
| `files/profiles.json` | cc-files | профили подключений ФМ |
| `themes/*.json` | CashControl (R/W), утилиты получают тему через env | `CustomThemeDto` |
| `logs/` | все | логи приложения и терминалов |
| `webview/`, `webview_db/` | CashControl, cc-dbui | изолированные профили WebView2 |
| `seen_update.txt`, `updates/pending/` | CashControl | состояние hot-обновлений |


---

## 5. Фактические точки сложности и технического долга

### 5.1. Монолитные файлы (>1000 строк)

| Файл | Строк | Замечание |
|---|---|---|
| `tauri-ui/frontend/app.js` | 4730 | один SPA на 6 типов окон (main, term, db, vnc, kb, их standalone-версии); mountStandaloneDb ~1900 строк |
| `tauri-ui/frontend/styles.css` | 2855 | единая таблица стилей для всех окон |
| `native/app/src/main.rs` | 2845 | **не в dist**; монолит прежней Slint-архитектуры |
| `native/app/ui/main.slint` | 2853 | **не в dist** |
| `tauri-ui/src-tauri/src/cash_ops.rs` | 2348 | SSH + настройки + крипто + коллекторы + команды + запуск утилит + алиасы в одном модуле |
| `native/files/src/ops.rs` | 2036 | все операции ФМ в одном файле |
| `native/dbviewer/src/panel.rs` | 1042 | **не в dist** |
| `native/termui/src/window.rs` | 1219 | окно + ввод + transport + hosts + snippets |
| `native/files/src/app.rs` | 1148 | состояние + навигация + сессии |
| `tauri-ui/src-tauri/src/lib.rs` | 1009 | ~60 команд + темы + окна + регистрация |

### 5.2. Ручная низкоуровневая реализация

- **Сокеты/протоколы**: собственный RFB-клиент (чтение по-байтово, ручное кадрирование, конверсия пиксельных форматов), собственный SCP-1 (`cc-ssh::scp`: ScpWire, ScpHeader, ACK-циклы, хвостовой `\n`/0x00), собственная RawSftpSession поверх russh-канала (SSH-strings, want_reply, обработка WindowAdjusted), SHA-256 «с нуля» в `updater.rs`.
- **Рендеринг текста/графики**: три собственных растеризатора в RGB-буфер — терминал (`termui/screen.rs`), редактор (`files/editor.rs`), глифы через fontdue; VNC — ручной блинк патчей в framebuffer.
- **Обходные пути UI-фреймворков**: рендер Slint-«изображений» из буферов вместо виджетов; polling-таймеры 16 мс вместо событий (терминал, VNC, detect закрытия окна); передача кадров VNC бинарным `tauri::ipc::Response` мимо JSON; логика window-closing через `is_visible()`-таймер.
- **Кодировки**: собственный UTF-8/cp1251 fallback-декодер (`pty_decoder.rs`, `ExecResult::decode`), 5 кодировок редактора, парсер `ls -la`, посимвольные сканеры (guard read-only в `cc-info`).
- **ОС-специфика**: DPAPI через windows-sys (`LocalFree`, RtlGenRandom через `SystemFunction036`), clipboard-win с ретраями 10×15 мс, rename-поверх-запертого-exe для hot-обновлений, sidecar-`.lock` для known_hosts, изоляция WebView2-профилей.
- **Батчи SSH**: склейка shell-скриптов с текстовыми маркерами `===CC_F_i===`/`===CC4HW:key===` и разбор по ним (хрупко к отсутствию `\n`-разделителей — известные инциденты зафиксированы в AGENTS.md).

### 5.3. Дублирование между модулями

- **Крипто-слой чтения keystore**: логика «read `.keystore` → DPAPI-unwrap → Fernet» реализована независимо в `tauri-ui/.../cash_ops.rs`, `native/termui/src/main.rs::load_fallback_ssh_cfg`, `native/app/src/keystore.rs` (константа entropy повторена в 3+ местах; в `cc-crypto` она не вынесена).
- **Темы**: 4 независимых набора цветовых токенов — CSS-переменные (webview), Slint-свойства `terminal.slint` (тернарные цепочки по `theme-name`), `files/ui/theme.slint`, дефолтные JSON-темы в `lib.rs` (захардкожены).
- **resolve_data_dir / dbui_data_dir / snippets_path**: три реализации «exe → родитель bin → root → data».
- **Ввод клавиатуры**: маппинг русской раскладки («ы»→w и т.п.) повторён в `termui/window.rs` и `files/keys.rs`.
- **Крейты-дубли функциональности**: `cc-vt100` (свой VT-автомат) vs `alacritty_terminal` в cc-termui; `cc-dbviewer` (Slint DB-просмотрщик) vs webview-`cc-dbui`; `cc-app` (Slint-оболочка) vs Tauri-оболочка. Все три первых — в workspace, но не в дистрибутиве.
- **Запуск утилит**: env-контракты дублируются константами в `cash_ops.rs` и чтением в `main.rs` каждой утилиты (строковые ключи, без общего крейта).

### 5.4. Сложность сборочного пайплайна

- Две отдельные cargo-цели с разными target-каталогами (`native/` и `tauri-ui/src-tauri/`), GNU-тулчейн с ручным self-contained PATH (`as.exe` скопирован руками — воспроизводимость зависит от машины).
- `cc-publisher` — самодельный CI: 5 шагов, включая запуск `ISCC.exe` дважды (обычный/public), diff-публикацию по SHA-256 и снапшоты; ошибка на любом шаге не атомарна.
- Сборка зависит от локальных инструментов: Inno Setup 6 в `C:\Program Files (x86)\`, w64devkit в репозитории, офлайн-кеш crates.
- `scripts/build_dist.py` (2052 строки Python) ссылается на пути прежней архитектуры (`native/bridge`, `cashcore.pyd`) — с текущей раскладкой несовместим, де-факто заменён `cc-publisher`.

### 5.5. Мёртвый/переходный код в workspace

`cc-app` (6014+2853), `cc-dbviewer` (6674+1780), `cc-vt100` (1639), `cc-info` (643) — 19 612 строк в workspace, не входящие в дистрибутив; `cc-app` тянет все остальные крейты. `load_theme_tokens` (lib.rs:158) зарегистрирован как Tauri-команда, потребителей во фронтенде нет.

---

## 6. Краткие выдержки ключевых интерфейсов

### 6.1. cc-ssh (native/ssh/src/session.rs)

```rust
pub struct ExecResult { pub exit_code: i32, pub stdout: Vec<u8>, pub stderr: Vec<u8> }
pub enum SshError { AuthFailed { attempts }, HostKeyMismatch { host }, ConnectTimeout { host },
                    CommandTimeout, Disconnected(String), Transport(String) }
pub enum HostKeyDecision { Trusted, FirstUse, Mismatch }
pub enum GateVerdict { Accept, Reject, ForgetAndAccept }
#[async_trait] pub trait HostKeyGate: Send + Sync {
    async fn decide(&self, decision: HostKeyDecision, expected_fingerprint: Option<String>,
        algorithm: String, bits: usize, actual_fingerprint: String) -> GateVerdict;
}
pub enum SshEvent { HostKey {..}, StreamLine { id, line }, StreamEnd { id, exit_code, stderr },
                    Disconnected { reason } }
impl SshSession {
    pub fn new(host, port, login, passwords: Vec<String>, known_hosts_path, gate: Arc<dyn HostKeyGate>,
        events: EventBus, connect_timeout, exec_timeout, channel_limit, keepalive_interval,
        keepalive_max, auth_pause) -> Self;   // 13 аргументов
    pub async fn connect(&self) -> Result<String, SshError>;          // перебор паролей
    pub async fn exec(&self, command: &str, timeout: Duration) -> Result<ExecResult, SshError>;
    pub async fn pty_open(&self, cols: u32, rows: u32, term: &str) -> Result<Arc<PtySession>, PtyError>;
    pub async fn sftp_open(&self) -> Result<Arc<KernelSftp>, SftpError>;
    pub async fn scp_upload / scp_download(...);
    pub fn is_connected(&self) -> bool;
}
```

### 6.2. cc-db (native/db/src/session.rs)

```rust
pub enum CellValue { Null, Bool, Int(i64), Float(f64), Text(String), Json(String), Timestamp(String), Other(String) }
impl DbSession {
    pub fn new(ip, port, login, database, connect_timeout, query_timeout) -> Self;
    pub async fn connect(&self, passwords: &[String]) -> Result<(), DbError>;  // перебор, 28P01 продолжает
    pub async fn query_full(&self, sql: &str, params: &[&str]) -> Result<(cols, rows, affected), DbError>;
    pub async fn execute_params(&self, sql: &str, params: &[String]) -> Result<u64, DbError>;
    pub fn is_connected(&self) -> bool;   // !is_closed()
}
```

### 6.3. cc-core VNC (native/core/src/vnc)

```rust
pub struct RectPatch { pub x: u16, pub y: u16, pub width: u16, pub height: u16, pub rgba: Vec<u8> }
pub enum VncEvent { Frame { patches: Vec<RectPatch> }, Resized { width, height }, Bell, Closed }
pub enum Cmd { Pointer { x: u16, y: u16, mask: u8 }, Key { keysym: u32, down: bool },
               SetDepth(Depth), Close }
pub fn spawn(host: &str, port: u16, depth: Depth) -> SessionHandle;  // mpsc cap 64
```

### 6.4. Tauri IPC (основные контракты)

```rust
// VNC: бинарный кадр поверх invoke
vnc_poll_frame(ip) -> tauri::ipc::Response  // [0][w:u16][h:u16][rgba] | [1][w][h][n][x][y][w][h][rgba]...
vnc_poll_state(ip) -> VncStateDto { connected, closed, width, height, error }
// Терминал
term_poll(ip) -> TermPollDto { chunks: Vec<String>, closed: bool, reason: Option<String> }
// Обновления
check_and_apply_updates(app, source_url) -> AutoUpdateOutcome
UpdateManifest { release_id, version, changelog, modules: HashMap<String, ModuleEntry> }
ModuleEntry { version, target, sha256, size, hot_reload, url }
```

### 6.5. cc-files ФС-абстракция (native/files/src/vfs.rs)

```rust
#[async_trait] pub trait FsSource: Send + Sync {
    async fn list(&self, path: &str) -> Result<Vec<Entry>, FsError>;
    async fn stat(&self, path: &str) -> Result<Entry, FsError>;
    async fn open_read(&self, path: &str, offset: u64) -> Result<Reader, FsError>;   // Pin<Box<dyn AsyncRead+Send>>
    async fn open_write(&self, path: &str, offset: u64, truncate: bool) -> Result<Writer, FsError>;
    async fn rename/remove_dir/set_mtime/chmod/roots/close/is_alive(...);
}
```

### 6.6. Env-контракты запуска (де-факто IPC)

```text
TERMUI_HOST/PORT/LOGIN/PASS/PASSWORDS_JSON/KNOWN_HOSTS/THEME
CC_FILES_DATA_DIR/HOST/PORT/LOGIN/PASS/START_DIR/THEME
DBUI_IP/THEME/DATA_DIR
window.__CC_INIT__ = { view: "db"|"term"|"vnc"|"kb", ip, theme, depth? }   // webview-окна
```

---

*Досье составлено автоматически по фактическому состоянию кода и замерам; строки кода и размеры бинарников зафиксированы на дату среза.*

