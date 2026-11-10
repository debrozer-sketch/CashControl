# Кусок 3а: SSH-транспорт и exec на russh

Дата: 2026-11-10
Спека-родитель: docs/specs/2026-11-09-hybrid-rust-port-design.md
(«Порядок портирования», шаг 3). Разведка: карта SSH-слоя _3 и аудит
russh-прототипа (бандл, master 6275064) — в истории сессии.

## Замысел

SSH-слой — крупнейший кусок порта. Он делится на три среза; этот кусок —
первый: **транспорт, аутентификация, TOFU, exec, стриминг**. Терминал
и файловый менеджер остаются на asyncssh (решение пользователя): их
потребности (PTY, SFTP/SCP) — срезы 3б/3в.

## Границы куска 3а

**В ядро (russh 0.46):**
- connect с перебором паролей (PasswordManager через мост), TOFU в том
  же handshake без второго подключения (дефект 3.x устраняется);
- known_hosts-стор: формат `_3` (`<host_expr> <ключ>`, `[host]:port`,
  одна строка на хост, дедуп), атомарная запись tmp+rename (дефект B9
  прототипа), межпроцессная блокировка;
- execute/execute_streaming: каналы, semaphore (4 → параметр, дефект
  B4), terminate процесса на таймауте (B5, включая стриминг: ядро
  шлёт terminate по общему deadline), общий deadline, декод
  utf-8→cp1251 с межчанковым хвостом; backpressure — при заполнении
  канала событий (cap 64) ядро блокируется на записи, не дропает;
- graceful close/abort: Shared{CancellationToken, Mutex<Option<Handle>>}
  — abort = cancel + fire disconnect + обнулить handle (дефект B1
  прототипа — утечка соединения при живых инфлайт-командах); exec
  оборачивается в select по токену, включая ожидание семафора;
  логика `_closing/is_closing` из _3 (ошибки дропа при штатном
  закрытии — одной строкой без стека); successful_password сбрасывается
  при abort (его читают toolbar/drop_upload);
- liveness: is_connected честный — ядро держит watcher-событие
  Disconnected (russh 0.46 не даёт запроса состояния Handle);
- keepalive (интервал/счётчик — параметры), дефолтный таймаут команды
  30с на границе API, None не прокидывается в ядро (B10).

**Остаётся в Python:**
- диалог TOFU (hostkey_confirm) — асинхронный колбэк моста;
- SSHSession-фасад, SessionInterface, CashSession — API прежний;
- перебор паролей — PasswordManager остаётся Python, ядро получает
  список паролей на вызов;
- коллекторы, shell-протоколы, psql-обёртки;
- FM (SFTP/SCP/бэкенды), терминал (PTY), SCP-передачи collect.py —
  до срезов 3б/3в ходят через собственные asyncssh-соединения
  (паттерн drop_upload из _3).
- DB-слой (asyncpg, без туннелей) — вне SSH.

## Источник кода

Прототип: `cashcontrol/rust/core/src/transport/{ssh,known_hosts}.rs`
(~720 строк, приёмка на физической кассе, юнит-тесты). Переносится с
аудитом: берутся known_hosts.rs (плюс атомарная запись), TofuHandler,
exec_once (Eof=>continue до Close), типы ошибок (SshError:
ConnectTimeout/AuthFailed/HostKeyMismatch/Disconnected), декод
ExecResult. Чинятся B1/B2/B3/B4/B10. FRB-слой (ssh_api.rs) выбрасывается.

## Контракт моста (poll-модель, как VNC)

```
cashcore.SshSession(host, port=22, username="tc")
  .connect(passwords: list[str], connect_timeout_s=15, keepalive_s=15) -> str
      # пароль, на котором удалось войти (для PasswordManager.cache_success)
      # TOFU: событие в канал событий → hostkey_confirm → decision()
  .execute(command, timeout_s=30) -> dict
      # {stdout, stderr, exit_code, success}
  .execute_streaming(command, timeout_s=600) -> subscription
      # строки stdout — в канал событий; управление — событиями
  .disconnect() / .abort() / .is_connected() / .last_password
```

- События — в общий канал сессии (как у VncSession):
  HostKey{decision: first|changed, expected_fingerprint, actual} —
  GUI-диалог различает первый контакт и смену ключа, для mismatch
  доступно действие «забыть хост» (known_hosts.forget);
  StreamLine{...}; StreamEnd{exit_code, stderr} — терминальное событие
  стриминга (collect.py читает exit_code/stderr после стрима);
  Disconnected{reason}.
- TOFU-решение: Python вызывает `handle_host_key(accepted: bool)`;
  ядро ждёт oneshot с таймаутом, таймаут = reject; sender одноразовый,
  пересоздаётся на каждый connect.
- GIL: все блокирующие вызовы под allow_threads; execute из
  SSHSession — через asyncio.to_thread (мост синхронный).
- known_hosts путь задаётся с Python-стороны (data-каталог профиля).
- Сериализация: connect к одному хосту — под блокировкой ядра
  (паритет `_connect_lock` из _3).
- Паритет деталей _3: PasswordChangeRequired маппится в AuthFailed
  (russh не различает); strip() stdout/stderr делает Python-фасад
  (мост возвращает сырое); connect-таймаут моста меньше таймаута
  CashSession (15с внешняя обёртка, 10с внутри — вложенность без
  гонки).

## Анти-пример

Переносить весь SSH-слой _3 одним куском (PTY+SFTP+SCP+FM+терминал):
месяц без работающего приложения и потеря asyncssh-страховки. Срез
3а закрывает самый частый путь (коллекторы: 10 из 10 через execute) и
оставляет приложению работающий терминал/FM на asyncssh.

## Риски

- **dropbear**: отказ каналов после серии exec — semaphore в ядре
  (как в _3 и прототипе); живая проверка на 172.18.105.97 (ubuntu) и
  последующая на TinyCore-кассах.
- **TOFU-колбэк через мост**: асинхронность (диалог Qt) — ядро ждёт
  решения в oneshot-канале с таймаутом; headless-фолбэк _3 сохраняется.
- **Перебор паролей**: пауза между попытками (дефект B6) — 0.3с,
  параметр.
- **Пароли в логах**: никогда; тест-сторож на stdout моста.

## Критерии приёмки

1. Rust-тесты крейта: known_hosts (парсинг/запись/атомарность),
   exec-фрейминг (мок-сервер), декод cp1251-хвоста, ошибки.
2. pytest моста: connect/execute round-trip против локального мока;
   TOFU-колбэк; стриминг; graceful close без ERROR-стеков.
3. Интеграция: полный pytest зелёный (коллекторы гоняются на моках),
   ruff чист.
4. Живая проверка: сбор информации по 7 секциям на 172.18.105.97 через
   russh, VNC-запуск x11vnc через russh-exec, переключение вкладок без
   утечек соединений (log-сигнатуры _3: «Сбор завершён», без ERROR).
5. Коммиты по задачам, merge в master, AGENTS.md.
