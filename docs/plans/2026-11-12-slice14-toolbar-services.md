# Срез 14: сервисы тулбара

## Цель
Оживить действия тулбара после VNC: restart, reboot, ssh, winscp, db; logs/keyboard/about/commands — заглушки (stdout). Терминал и файловый менеджер — отдельные срезы.

## Часть A — restart / reboot (реальные, SSH)
- `restart_cash`: `cash restart` (TOML `_builtin_restart.toml`, timeout 60, без confirm, show_output=false).
- `reboot_cash`: `cash reboot`, ignore_disconnect=true (касса рвёт соединение — это успех), confirm-диалог в UI перед запуском.
- Выполнение: cc-core SSH-сессия (как при инвентаризации): connect → exec → notify в UI (notifications-панель).
- Порядок: если сессия к ip уже открыта — переиспользуем; иначе разовое подключение с подбором пароля (как inventory).

## Часть B — внешние инструменты
- `ssh` → KiTTY (`soft/kitty.exe` или путь из настроек): `kitty.exe login@ip -P port -pw <пароль>`. Пароль — успешный из SSH-сессии кассы (в памяти, без сохранения). Sync hostkeys KiTTY (реестр) — НЕ переносим (KiTTY спросит ключ сама; упрощение зафиксировано).
- `winscp` → WinSCP (`soft/WinSCP.exe` или настройка): URI `scp://ip:port/` (tinycore) / `sftp://` (ubuntu), `/username=`, `/password=<tmpfile>` + `/passwordsfromfiles`, `/hostkey=<fingerprints из data/known_hosts>` (если нет — предупреждение-notify, запуск без /hostkey), `/rawsettings AuthKI=0 AuthTIS=0 AuthGSSAPI=0`. Tmpfile пароля: %TEMP%, удаление через 30 с.
- `db` → pg-клиент по эталону python (`_pg_btn`); при реализации уточнить, что запускается.
- Десятая логика: python шлёт создание-flags 0x08000000 (CREATE_NO_WINDOW) на Windows — в Rust: CREATE_NO_WINDOW / DETACHED_PROCESS, spawn без ожидания.

## Часть C — заглушки stdout
- `logs`, `keyboard`, `about`, `commands` → println + notify «в разработке» (уже частично так).

## Не входит (отдельные срезы)
- Встроенный SSH-терминал (вкладка/окно с PTY).
- Встроенный файловый менеджер (SFTP-броузер).
- Настройки/мастер (срез 15).

## Порядок
1. Часть A (restart/reboot + confirm + notifications) — видимый прогресс сразу.
2. Часть B (kitty, winscp, db) — по эталонам python.
3. Проверки на кассе 172.18.105.97; тесты cc-app/cc-core; коммит `slice14-toolbar-services`, merge по команде.

## Риски
- Пароль для kitty/winscp: если инвентаризация кассы ещё не делалась в этой сессии — пароля нет; python брал из PasswordManager (хранилище). В Rust пока только из живой сессии; иначе notify «подключитесь к кассе».
- `cash restart` выводит прогресс не мгновенно; show_output=false — только notify успех/ошибка.
