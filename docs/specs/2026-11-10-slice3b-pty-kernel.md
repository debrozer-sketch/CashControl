# Спека среза 3б: PTY-терминал на ядре (russh)

Дата: 2026-11-10
Ветка: slice3b-pty
Разведка: субагент 2026-11-10 (терминал — child-процесс pythonw, asyncssh,
~3300 строк; в прототипе PTY на Rust нет — писать по examples russh 0.46).

## Текущее состояние

Терминал — отдельный процесс `pythonw terminal/main.py` (изоляция event
loop'ов: repaint-флуд не тормозит пинги/коллекторы основного приложения).
Внутри child: asyncssh `create_process(term_type, term_size, encoding=None)`
→ PtyStream (core/pty.py: asyncio-читатель + utf-8 декодер с межчанковым
хвостом + fallback cp1251 + нарезка 4096 + GC-костыль) → pyte-эмулятор →
Qt-рендер. Своё TOFU-соединение в core/connection.py, свой known_hosts
формат `[addr]:port` даже для порта 22 — расходится с host_expression ядра
(голый host для 22).

## Цели

1. **PTY в ядре (cc-ssh).** `request_pty` + `request_shell` +
   `window_change` + байтовый поток. russh 0.46: Channel::request_pty
   (channels/mod.rs:169), request_shell (:192), window_change (:263),
   wait() → ChannelMsg. Референсы: examples client_exec_interactive.rs,
   ratatui_app.rs.
2. **Декодер в ядре.** utf-8 с межчанковым хвостом, fallback cp1251 —
   kernel-side (encoding_rs уже в cc-ssh), PtyData-событие несёт
   готовый текст. Python GC-костыль умирает вместе с PtyStream.
3. **TOFU на ядре.** Child подключается через kernel SshSession
   (мост): врата hostkey_confirm, общий known_hosts, host_expression
   ядра — дубль TOFU из core/connection.py уходит, третий формат
   записей не появляется.

## Не входит (границы)

- Эмулятор pyte (445 строк патчей), весь ui/*, data/profiles, launcher —
  остаются в Python.
- Child-процесс pythonw сохраняется (изоляция циклов — архитектурное
  решение пользователя).
- Передачи/SCP — срез 3в.
- file_manager (свой asyncssh-стек) — не трогается.

## Дизайн ядра

- `SshSession::pty_open(cols, rows, term: &str) -> Arc<PtySession>`:
  открывает канал МИМО семафора channel_limit (живой терминал не
  съедает один из 4 каналов кассы; отдельный once-слот, лимит 1 pty),
  request_pty(want_reply=false, term, cols, rows, 0, 0, &[]),
  request_shell(false). Архитектура — **актёр**: PtySession держит
  unbounded-sender команд PtyCmd{Write(Vec<u8>), Resize, Close};
  читатель-таск в select! по {cmd_rx, channel.wait(), shared.token}:
  Data/ExtendedData → декодер → PtyData{text}; ExitStatus → запомнить
  код; завершение ТОЛЬКО по Close|None (Eof → продолжить: код приходит
  до Close, закрытие по первому из трёх теряло exit code); once-flag
  на закрытие. write из GUI-потока — синхронный send без block_on;
  Arc<Mutex<Channel>> отклонён (blocking_lock против await'а читателя
  = дедлок; поля Channel pub(crate)).
- `PtySession` (interior mutability, Arc, как у SshSession):
  `write(&self, data: &[u8])` (PtyCmd::Write, без drain — паритет
  pty.write_sync), `resize(&self, cols, rows)` (window_change),
  `close(&self)` (PtyCmd::Close + сброс слота), `poll(&self) ->
  Option<PtyEvent>` (try_recv), `is_alive(&self) -> bool`.
- **Backpressure (уточнение):** при полном pty-mpsc (cap 256)
  читатель блокируется на send().await, но внутренняя очередь
  ChannelMsg russh — unbounded: TCP не останавливается, данные не
  теряются, память растёт на время флуда (mc/dmesg — мегабайты,
  приемлемо). Тест — отсутствие потерь, не блокировка сети.
- Владение: слот Weak<PtySession> в Shared; disconnected-колбэк
  рассылает PtyClosed{reason} всем живым pty; abort() и close()
  сбрасывают слот (после abort+reconnect повторный open_pty валиден).
- Декодер: аккумулятор байт; utf-8 строгий, неполный хвост — держится
  до следующего чанка/закрытия (на закрытии — fallback cp1251 для
  хвоста, фикс дефекта PtyStream, который хвост терял). Некорректная
  последовательность → cp1251-интерпретация этого чанка (паритет
  core/pty.py).
- События pty идут в СВОЁ подключение-канал (не в общий event mpsc
  SshSession: смешение строкового стриминга и байтового флуда сломает
  оба). Один канал — один mpsc; несколько терминалов — несколько pty
  (лимит не завязан на channel_limit 4? Решение: pty-каналы считаются
  отдельным бюджетом, лимит 1 pty на SshSession — терминал один на
  кассу; вторая попытка → ошибка).
- Kernel SshSession::pty_open возвращает ошибку, если сессия не
  подключена; разрыв соединения (disconnected-колбэк) закрывает все
  pty (событие PtyClosed с причиной).

## Дизайн моста

- `SshSession.open_pty(cols=80, rows=24, term="xterm") -> PtyBridge`
  (новый pyclass: Arc<PtySession>; open — block_on в allow_threads).
- PtyBridge: `write(data: bytes)` (синхронный send, без block_on),
  `resize(cols, rows)`, `close()`, `poll() -> dict | None`
  ({"type": "pty_data", "text": str} | {"type": "pty_closed",
  "exit_code": int|None}), `is_alive() -> bool`; после закрытия
  write/resize — no-op без исключений.

## Дизайн Python (терминальный child)

- `core/connection.py` заменяется: child строит kernel SshSession
  (мост) с вратами hostkey_confirm (общий known_hosts data/known_hosts,
  sidecar-lock ядра) и паролями из профиля. ВАЖНО: child сам вызывает
  hostkey_confirm.set_handler (глобальный set_handler из main app в
  child не регистрируется — иначе тихий no_ui-фолбэк, обход TOFU);
  connect — через asyncio.to_thread (block_on из главного потока qasync
  против диалога = взаимоблокировка; колбэк доставляет решение
  run_coroutine_threadsafe на главный цикл, как в main app).
- `core/pty.py`: PtyStream заменяется тонким PtyBridge-адаптером: тот
  же интерфейс для session.py (write/resize/disconnect/disconnected-
  семантика), чтение — poll в qasync-цикле QTimer 16 мс (модель
  виджета VNC), данные → _emit_output (нарезка 4096 остаётся в Python,
  GC-костыль можно оставить — безвреден).
- Пароль child'у: как раньше первой строкой stdin (в argv не светить).
- known_hosts: терминал больше не пишет свои записи — пишет ядро
  (формат host_expression: голый host для порта 22). Миграция старых
  терминальных записей `[addr]:port` при порте 22: чтение терпимо к
  обоим форматам? Решение: kernel known_hosts host_expression(22) =
  голый host; старые терминальные записи `[addr]:22` в общем файле
  останутся неиспользуемыми (не вредят, тест test_terminal_known_hosts
  пересматривается: единый источник теперь ядро).

## Review Focus

- Backpressure: при флуде (mc, dmesg) данные не теряются и не
  блокируют GUI-поток (блокируется читатель ядра → TCP-окно).
- PtyClosed ровно один раз; после close() poll возвращает None,
  write безопасен (no-op).
- Разрыв сети → PtyClosed с причиной, child показывает disconnect, а
  не зависает.
- Пароли не в repr/логах (сторож).
- Один pty на сессию; повторный open_pty до закрытия — явная ошибка.
- Тесты: FakeBridge-pty (poll-очередь событий), живой тест на кассе
  (bash-echo, resize, UTF-8 вывод, закрытие exit code).
