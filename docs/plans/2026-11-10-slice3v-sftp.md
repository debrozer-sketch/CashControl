# План среза 3в: SFTP-сессия в ядре (russh-sftp)

Дата: 2026-11-10
Спека: docs/specs/2026-11-10-slice3v-sftp-kernel.md
Ветка: slice3v-sftp
Зависимости: russh-sftp 2.4.0 (в Cargo.lock транзитивно russh 0.46 —
перенести в прямые deps cc-ssh), russh 0.46 (Channel, channel_open_session,
request_subsystem).

## Правила среза

- TDD по задачам; ruff `src tests`; toolchain и сборка pyd по AGENTS.md.
- Живая проверка: только Ubuntu-касса 172.18.105.97, вне каталогов
  касс — /tmp; запись после чтения и только малыми файлами.
- Прогресс/отмена — poll-модель моста, никаких колбэков.

### Задача 1: SFTP-сессия в cc-ssh (metadata-операции)

- Produces: `native/ssh/src/sftp.rs` (KernelSftp), интеграция в
  session.rs (once-слот, disconnect/abort).

- [ ] **Шаг 1:** failing Rust-тесты (unit, без сети): ошибки
  SftpError тегируются (AlreadyOpen, NoSubsystem, NotConnected,
  NotFound, Cancelled); once-слот: второй sftp_open → AlreadyOpen;
  disconnect гасит слот (повторный open после reconnect разрешён);
  list_dir/stat/mkdir/rename/remove/chmod/chown — контракт
  KernelSftp (сигнатуры над трейтом-каналом, чтобы тестировать без
  сервера: мок-реализация SftpOps).
- [ ] **Шаг 2:** фиксируем фактический API: `channel_open_session()`
  → Result<Channel<Msg>> (russh client/mod.rs:468), `Channel::
  request_subsystem(want_reply, name)` (channels/mod.rs:213) —
  want_reply=true + чтение ChannelMsg::Failure до into_stream()
  (channels/mod.rs:335); `RawSftpSession::new(stream)` требует
  AsyncRead+AsyncWrite+Unpin+Send+'static; init(), errno-маппинг
  (StatusCode::NoSuchFile → NotFound, OpUnsupported); фоновая задача
  russh-sftp живёт под block_on рантайма — все операции KernelSftp
  только через block_on моста.
- [ ] **Шаг 3:** реализация: sftp.rs (обёртка над **RawSftpSession**:
  open/read/write/close-хэндлы, lstat/setstat, mkdir с mode,
  extended posix-rename — только temp→target; rename без overwrite;
  Mutex сериализации RPC; once-слот в Shared (session.rs:224-235),
  гашение в disconnected (:322), disconnect (:695), abort (:711 —
  drop/mark, best effort); NoSubsystem из ChannelMsg::Failure,
  sftp_timeout из таймаута init), session.rs (sftp_open,
  disconnect/abort → close_sftp).
- [ ] **Шаг 4:** `cargo test -p cc-ssh` зелёные, clippy чист;
  коммит `feat(ssh): sftp session in kernel`.

### Задача 2: передачи (upload/download) с прогрессом и отменой

- [ ] **Шаг 1:** failing Rust-тесты: потоковое копирование по блокам
  (мок SftpOps считает блоки), прогресс-события в очереди (cap,
  вытеснение старых, финальное {transferred: total} гарантировано),
  atomic: temp-суффикс + posix-rename (фолбэк remove+rename), при
  ошибке/отмене temp удаляется; cancel() прерывает передачу (token в
  select!), cancel/poll_progress не блокируются RPC-Mutex; preserve
  mtime — setstat после копирования; сторож неактивности 60 с — на
  стороне Python по poll_progress (спека).
- [ ] **Шаг 2:** реализация: tokio::task + CancellationToken; очередь
  прогресса (std, cap 32, агрегация ≤50 мс); read_file с лимитом
  байт; write_file_atomic; локальные файлы — std::fs/tokio::fs;
  копирование через raw хэндлы (tokio File недоступен).
- [ ] **Шаг 3:** `cargo test -p cc-ssh` зелёные, clippy чист;
  коммит `feat(ssh): sftp transfers with progress and cancel`.

### Задача 3: мост SftpBridge

- [ ] **Шаг 1:** failing pytest tests/test_sftp_bridge.py (фейк
  KernelSftp на стороне Python — как _pty_fakes): open_sftp без
  connect → RuntimeError; операции → словари/значения; poll_progress
  → dict или None; cancel; is_open; ошибки тегов → RuntimeError;
  cancel во время активной передачи не блокируется Mutex.
- [ ] **Шаг 2:** реализация: native/bridge/src/sftp.rs (SftpBridge:
  Arc<KernelSftp>; методы — block_on в allow_threads; poll_progress;
  cancel; close), SshSession::open_sftp в bridge/src/ssh.rs, mod sftp
  в lib.rs; пересборка pyd.
- [ ] **Шаг 3:** pytest зелёные, ruff чист; коммит
  `feat(bridge): sftp session bridge`.

### Задача 4: фасад и потребители (dual-транспорт)

- [ ] **Шаг 1:** failing pytest: фасад core/sftp.py (async-обёртки,
  типизированные ошибки, валидация args); SftpBackend — dual-mode:
  kernel-сессия опциональным параметром, без неё прежний asyncssh-путь
  (тесты test_backend_selection.py переписываются под kernel-probe);
  drop_upload — kernel SshSession для SFTP-тракта, NoSubsystem →
  прежний asyncssh-dial (TinyCore не трогается);
  test_drop_upload_transport.py переписывается (пины asyncssh.Error,
  conn.close/wait_closed, _connect_for_transfer);
  drop_upload.py:172 getattr(ssh, "_conn") → ssh.is_connected;
  collect.py download_file — kernel на Ubuntu, dial сохраняется для
  TinyCore; TransferOptions.preserve_permissions — новое поле.
- [ ] **Шаг 2:** реализация: core/sftp.py; правки
  builtin/file_manager/sftp_backend.py, backends.py (probe sftp_open
  опциональным kernel-параметром; cli.py:125 — без сессии,
  NoSubsystem → ScpShellBackend), gui/drop_upload.py, core/ssh.py
  (dual-транспорт download_file, удаление мёртвого upload_file,
  фасад session.py:240-254; ABC session_interface.py:48-52 остаётся).
- [ ] **Шаг 3:** полный pytest + ruff; коммит
  `feat(sftp): python consumers on kernel sftp`.

### Задача 5: живая проверка и merge

- [ ] Живой Rust-тест sftp_live.rs (по образцу pty_live.rs, opt-in
  env): 172.18.105.97 — list_dir /tmp, stat, mkdir/rmdir в /tmp,
  rename, upload с прогрессом и отменой (малый файл), download,
  atomic-запись, повторный open → AlreadyOpen. Проверка NoSubsystem
  на TinyCore (172.17.11.1) — только попытка open (чтение).
- [ ] GUI-проверка: CashSCP на .97 (list/copy/отмена очереди),
  drop_upload на .97 (SFTP-тракт), collect на .97 (download tar).
- [ ] merge slice3v-sftp → master; AGENTS.md уроки; пересборка pyd.
