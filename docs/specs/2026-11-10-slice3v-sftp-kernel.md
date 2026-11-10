# Спека среза 3в: SFTP-сессия в ядре (russh-sftp)

Дата: 2026-11-10
Ветка: slice3v-sftp
Разведка: 2026-11-10 (транспорт и PTY уже на Rust; передачи — на
Python, три независимых слоя с asyncssh: file_manager, drop_upload,
collect/ssh.py).

## Текущее состояние

Передачи файлов живут в трёх местах, каждое со своим asyncssh-соединением
и своим TOFU/аутентификационным дублем: CashSCP (`builtin/file_manager/`:
SftpBackend ~470 строк на asyncssh + ScpShellBackend 663 строки для
dropbear), drop_upload (GUI, отдельный dial с ретрями 0/2.5/5 с),
collect/ssh.py (`_ensure_transfer_conn` + `asyncssh.scp`). Ядро
(cashcore.SshSession) соединение для передач не отдаёт. SFTP-подсистема
есть только на Ubuntu-кассах (openssh); dropbear её не имеет — для
TinyCore работает ScpShellBackend (shell-метаданные + asyncssh.scp +
сериализация transfer_section).

russh-sftp 2.4.0 уже в Cargo.lock (транзитивно russh 0.46). API —
чистый stream (`S: AsyncRead + AsyncWrite + Unpin + Send`) поверх канала
russh: SftpSession (высокоуровневый) и RawSftpSession (низкоуровневый,
handle-ориентированный, extended → posix-rename). Серверная часть не
нужна. ВАЖНО (ревизия): поле session у SftpSession приватное —
posix-rename из высокоуровневой обёртки недостижим; KernelSftp
строится на **RawSftpSession** (open/read/write/close-хэндлы,
lstat/setstat, extended), копирование блоками через raw-хэндлы,
tokio File недоступен.

## Цели

1. **SFTP-сессия в cc-ssh.** Канал SFTP поверх SshSession: открывается
   вне channel_limit по образцу PTY (отдельный once-слот, лимит 1
   sftp-сессия, повторный open → SftpError::AlreadyOpen). Подсистема
   `sftp`: `request_subsystem(true, "sftp")` (want_reply обязателен —
   иначе отказ dropbear виден только как таймаут init) + чтение
   ChannelMsg::Failure из channel.wait() до into_stream() → сразу
   SftpError::NoSubsystem; таймаут init (10 с, паритет
   SFTP_SUBSYSTEM_TIMEOUT) — отдельная ошибка sftp_timeout.
2. **Полный набор операций RemoteFsBackend в ядре** (контракт —
   Protocol в builtin/file_manager/models.py:293): list_dir, stat,
   mkdir, rename (posix-rename с фолбэком remove+rename), remove,
   chmod, chown, read_file, write_file_atomic, upload/download файла
   с прогрессом, отменой и atomic-семантикой (temp-суффикс + rename).
3. **Прогресс и отмена — poll-модель моста.** Передача выполняется
   в блокирующем вызове (to_thread на стороне Python), прогресс
   копится в очереди ядра, Python вычитывает poll_progress();
   cancel() гасит CancellationToken — temp-файл зачищается.
4. **Потребители переводятся на мост.** SftpBackend и drop_upload
   используют kernel SshSession вместо asyncssh-conn; collect.py
   download — тоже. Асинхронные обёртки и queue-логика остаются в
   Python.

## Не входит (границы)

- SCP-протокол в Rust (клиент `scp -t/-f` для dropbear) — отдельный
  срез 3г; ScpShellBackend не трогается.
- shell_runner, service.py (очередь/конфликты), CLI, GUI CashSCP —
  остаются на Python; меняется только транспортный слой SftpBackend.
- Раскладка каталогов, symlinks API (мёртвые парсеры readlink — не
  переносить).
- Мёртвый код удаляется в рамках среза: фасад core/session.py
  upload/download (:240-254), upload_file в core/ssh.py (живых
  вызовов нет; download_file переводится на ядро, asyncssh-dial
  `_ensure_transfer_conn` удаляется).

## Детали по задачам

- `SshSession::sftp_open() -> Arc<KernelSftp>` (обёртка над
  RawSftpSession): открывает канал вне лимита, handshakes SFTP-init.
  Полем в Shared — once-слот (как pty_slots); disconnect/abort гасят.
  Ошибка отсутствия подсистемы → SftpError::NoSubsystem
  (dropbear: channel failure) — фасад маппит на
  UnsupportedByBackendError, чтобы build_remote_backend честно
  уходил в SCP-бэкенд.
- Операции: сигнатуры повторяют RemoteFsBackend; list_dir — raw
  readdir отдаёт metadata вместе с записью (исчезает N+1 lstat —
  изменение пути sftp_backend.py:254-263); stat — **lstat**
  (symlink_metadata; паритет sftp_backend.py:257,268); rename —
  **без перезаписи** (голый rename, паритет sftp_backend.py:280-285),
  posix-rename + фолбэк remove+rename — только для temp→target в
  atomic-записи. chown с именами (`id -u/-g`) — остаётся в Python
  через SSHSession.execute, ядро принимает только uid/gid.
- upload/download: потоковое копирование блоками 32 КиБ через raw
  хэндлы (open/read/write/close); прогресс-событие на каждый блок
  (агрегация ≤50 мс); финальное событие {transferred: total}
  гарантировано (не вытесняется cap-очередью); options: recursive не
  нужен на этом уровне (сервис/GUI разворачивают каталоги в файлы),
  overwrite_policy решает Python до вызова, preserve_mtime —
  setstat после копирования; preserve_permissions — НОВОЕ поле
  TransferOptions (models.py:158-167, сейчас только preserve_mtime).
  atomic: temp-имя `<remote>.remfiles-part-<hex>` (паритет
  scp_backend.py:553), при ошибке/отмене — remove temp. Сторож
  неактивности 60 с (паритет _guarded_transfer) — по poll_progress
  на стороне Python.
- Мост: класс SftpBridge (Arc, без repr путей-секретов — путей нет,
  только хост): open/close, list_dir, stat, mkdir, rename, remove,
  chmod, chown, read_file (bytes, лимит), write_file_atomic, upload/
  download (block_on в allow_threads; RPC-сериализация Mutex'ом),
  poll_progress → dict {transferred, total?}, cancel. КРИТИЧНО:
  cancel/poll_progress НЕ берут RPC-Mutex (иначе дедлок: передача
  держит Mutex в block_on, cancel из GUI). Token/очередь — lock-free.
  Ошибки ядра → RuntimeError с тегами (sftp_not_connected,
  sftp_already_open, sftp_no_subsystem, sftp_timeout, sftp_not_found,
  sftp_cancelled, io:...) — паритет с SSH/PTY-мостом.
- Фасад `core/sftp.py` (тонкий, по образцу core/db.py): async-обёртки
  через asyncio.to_thread, ошибки → типизированные исключения,
  args-валидация. Подмена в тестах — фабрика `_make_sftp_bridge`.
- Потребители (dual-транспорт до среза 3г): SftpBackend
  (sftp_backend.py) — внутренности asyncssh → мост (интерфейс класса
  не меняется; CashSCP gui/session.py:231-255 строит бэкенд на своём
  asyncssh-dial — SftpBackend переводится в dual-mode: kernel-сессия
  опциональным параметром, без неё — прежний asyncssh-путь);
  drop_upload `_connect_for_transfer` — kernel SshSession для
  SFTP-тракта, при NoSubsystem — существующий asyncssh-dial
  сохраняется (TinyCore-тракт до 3г не трогается); `drop_upload.py:172`
  getattr(ssh, "_conn") → ssh.is_connected. collect.py download_file:
  kernel-передача на Ubuntu, asyncssh-dial `_ensure_transfer_conn`
  сохраняется для TinyCore до 3г. build_remote_backend: пробует
  kernel sftfp_open (опциональный параметр; cli.py:125 собирает conn
  сам), NoSubsystem → ScpShellBackend (порядок выбора сохраняется).
- Мёртвый код: фасад core/session.py:240-254 (методы ABC
  core/session_interface.py:48-52 остаются), upload_file в
  core/ssh.py (подтверждён мёртвым), download_file жив
  (collect.py:385) — переводится на dual-транспорт.
- Тесты на переписывание: test_drop_upload_transport.py (пинит
  asyncssh.Error, conn.close/wait_closed, _connect_for_transfer),
  test_backend_selection.py (фейки conn.start_sftp_client() —
  kernel-probe).

## Риски (из разведки)

- Лимит каналов dropbear: SFTP-слот один на сессию; конкурентные
  операции сериализуются Mutex'ом ядра (одна передача за раз —
  паритет concurrency=1 TransferQueue).
- Прогресс в poll-модели не должен копиться без конца: очередь
  прогресса cap, старые события выталкиваются (важен последний total).
- Отмена: cancel() должен прервать block_on-передачу (CancellationToken
  в select! копирования) и зачистить temp на сервере; зачистка —
  best effort. cancel/poll_progress — без RPC-Mutex (дедлок-риск).
- Два независимых потребителя одной kernel-сессии (collect download +
  drop_upload) конкурируют на RPC-Mutex без приоритета: долгая
  передача может голодать метаданные-операции; риск принят (отмена
  решает, паритет TransferQueue concurrency=1).
- Живая проверка только на Ubuntu (.97): чтение списков, stat,
  rename, upload/download с прогрессом и отменой, atomic; ничего не
  писать в каталоги касс вне /tmp.
