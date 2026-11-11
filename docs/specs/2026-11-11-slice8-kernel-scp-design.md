# Кусок 8: kernel-SCP + kernel-shell (снятие asyncssh) + спайк UI

Дата: 2026-11-11
Супер-документ: docs/specs/2026-11-09-hybrid-rust-port-design.md
Колея 2 (выбор пользователя): кусок 8 сейчас, спайк UI сразу после вливания.

## Зачем

После кусков 1–7 asyncssh остался в трёх ролях: (1) SCP-перенос для
dropbear-касс (FM + drop_upload + transfer-сессии collect'а), (2)
persist-shell для листингов FM там, где SFTP-подсистемы нет, (3) вторая
попытка SFTP. Снятие asyncssh — 1.67 МБ + bcrypt из dist; cryptography
остаётся до куска 9 (fernet). Спайк UI отвечает на reopened-вопрос
пользователя: достижим ли 95% визуального паритета QFluentWidgets на
Rust-тулките, и чего это стоит.

## Контракты и факты, от которых пляшем

- dropbear (TinyCore): SFTP-подсистемы нет; после нескольких exec
  перестаёт открывать новые каналы — поэтому питоновский
  SSHShellRunner держит один persist-shell канал и рамит команды
  маркерами (seq-номер + код выхода).
- dropbear портит соединение, где scp-канал сосуществует с другими —
  SSHScpProvider открывает ОТДЕЛЬНОЕ короткоживущее соединение на
  каждый перенос. Паритет: перенос = временная kernel-SshSession
  (TOFU/known_hosts общие, пишутся ядром).
- SSH-строки и EOF-нюансы уже отработаны в sftp.rs (u32-обрамление,
  Eof = пустой ответ).
- SCP-1 протокол: канал `scp -t <path>` (sink) / `scp -f <path>`
  (source), подтверждение 0x00 на каждую команду и каждые 8192 байта,
  T-команда (mtime/atime) + флаг -p preserve, ошибки — строка
  `scp: ...` вместо байта-подтверждения. Кавычки пути — shell-quoting
  на стороне клиента (ученный урок «ambiguous target»).

## Задачи

1. **cc-ssh::shell** — ShellSession: канал `shell` без PTY, маркерная
   рамка (порт shell_runner.py 1:1: seq, слив протухшего вывода,
   рестарт мёртвого канала, timeout). Rust-тесты на рамку/таймаут
   (env-gated live на .97).
2. **cc-ssh::scp** — scp_upload/scp_download поверх нового канала
   exec'а: протокол SCP-1, chunk 8 КБ, preserve, ScpError (1=фатально,
   2=фатально без сброса), shell-quoting пути. Rust-тесты env-gated.
3. **Мост** — `ssh_shell_run(cmd, timeout_s) -> {stdout, stderr, code}`,
   `ssh_scp_upload(local, remote, preserve)`,
   `ssh_scp_download(remote, local, preserve)`; pytest-стражи.
4. **Python-перепайка** — backends.build_remote_backend: цепочка
   kernel-SFTP → kernel-ScpShellBackend (asyncssh-ветки удаляются);
   SSHShellRunner/SSHScpProvider → тонкие обёртки над мостом;
   core/ssh.py transfer-сессии и drop_upload → временная kernel-сессия
   + scp; ssh_connect.py: asyncssh-TOFU удаляется (kernel уже покрывает).
5. **Сборка и живая проверка** — build_dist: asyncssh/bcrypt в
   SKIP_PKGS; live: .97 kernel-SFTP путь + принудительный SCP-путь
   (обход SFTP) + перенос туда-обратно; dropbear .1 — при появлении
   в сети. AGENTS.md, merge.

## Спайк UI (после вливания куска 8, одноразовый)

- **Цель:** факт вместо веры — какой процент визуального паритета
  QFluentWidgets достижим на Slint (первый кандидат: декларативность,
  fluent-стиль близок нативно; egui — immediate-mode, кастомный лук;
  cxx-qt/tauri — вторые кандидаты, оцениваются по итогам спайка).
- **Скоуп:** 1 рабочий день, одна ветка `spike-ui`, главный экран:
  панель касс + таблица + диалог подключения + пара кнопок в
  QFluentWidgets-стилистике (цвета/скругления/анимации наведения).
- **Метрика успеха спайка:** не «красиво», а таблица «элемент UI →
  трудозатраты до паритета» (шрифты, анимации, валидация ввода,
  кириллица, масштабирование). Верdict: продолжать колею UI или
  зафиксировать PySide6-фасад навсегда.
- **Правило:** спайк одноразовый; сохранение его кода — отдельное
  решение через новый дизайн-док.

## Не-цели куска 8

- fernet/пароли (кусок 9), pydantic (кусок 10), VT100/pyte (кусок 11).
- SFTP-подсистема в ядре для dropbear — dropbear её не умеет вовсе.
- Параллельные переносы на одной dropbear-сессии — каждое соединение
  персональное, как в asyncssh-версии.
