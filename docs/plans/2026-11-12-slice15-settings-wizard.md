# Срез 15: настройки + мастер первого запуска

## Цель
Диалог настроек (паритет settings_dialog.py, 4 раздела) и мастер первого запуска (setup_wizard.py, упрощённо). DB Viewer, встроенный терминал и файловый менеджер — срез 16.

## Часть A — диалог настроек (SettingsWindow)
- Slint-окно с меню слева: Подключение / Программы / Общие / Журналы (паритет _PAGES).
- Подключение: ssh_login, ssh_port, ssh_confirm_first_key, db_login, db_port, timeout, ssh/db пароли (textarea, строка = пароль).
- Программы: ssh_client_path, vnc_client_path, winscp_path, db_client_path, db_args_template. Без file-picker (нет зависимости rfd в кэше) — ручной ввод пути.
- Общие: max_tabs, info_cache_ttl (клампы как в python: 1..50, 10..3600).
- Журналы: путь к папке логов, кнопка «Открыть папку» (explorer).
- Сохранение: чтение settings.json в serde_json::Value → обновление ТОЛЬКО известных полей (неизвестные сохраняются) → атомарная запись (tmp + rename, .bak = последняя хорошая версия, паритет config_manager.save).
- Пароли: пустое поле → не трогаем; непустое → re-encrypt fernet (keystore::encrypt_passwords, добавить) и перезапись списка.
- После сохранения: обновить APP.cfg и APP.passwords (decrypt заново).

## Часть B — мастер первого запуска
- Триггер: settings.json отсутствует или ssh_passwords пусты → окно мастера (login, порт, пароли, пути программ опционально) → та же запись.

## Не входит (срез 16)
- DB Viewer (минимальный: базы/таблицы/просмотр), встроенный SSH-терминал, файловый менеджер.

## Порядок
1. keystore::encrypt_passwords + тест.
2. SettingsWindow slint + open/save в main.rs.
3. Мастер (Часть B).
4. Проверки на живой конфиге (сохранить неизвестные поля!), тесты, коммит `slice15-settings-wizard`, merge по команде.

## Риски
- Перезапись settings.json зеркалом Rust уничтожила бы неизвестные python-поля — поэтому запись только через Value-patch.
- rfd (файловый диалог) отсутствует в оффлайн-кэше — пути вручную.
