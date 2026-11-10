# Бэклог CashControl

Отложенные задачи. Сюда попадает всё, что осознанно не сделано сейчас:
мелкие улучшения, QoL и найденные, но ещё не закрытые дефекты.

Приоритеты: **высокий** (ломает функциональность или тихо глотает ошибки),
**средний** (мешает работе или чинит второстепенный сценарий),
**низкий** (косметика, документация).

---

## 3.9 — реализовано

Три пункта из кандидатов в 3.9 закрыты 2026-09-29, см. раздел
«Исправлено». Открытых пунктов не осталось.

## Исправлено 2026-09-29

Закрыто в ходе разбора. Оставлено здесь как памятка: если симптом вернётся,
правка и регрессионный тест уже на месте, ничего искать не нужно.

| Дефект | Где | Тест |
|---|---|---|
| `_chunk` объявлена внутри `enqueue_upload`, но вызывалась из `enqueue_download` и `enqueue_local_copy`: `NameError`, скачивание с кассы и локальное копирование не работали | `builtin/file_manager/gui/runtime.py` | `tests/test_file_manager_runtime_queue.py` |
| `contextlib.suppress(Exception)` не ловит `CancelledError`: отмена сбора убивала `db_connect_task` навсегда, панель информации застревала на скелетонах | `core/info/collectors/_db_task.py` (новый), `barcode_scanner.py`, `scales.py` | `tests/test_db_task_cancellation.py` |
| `VncPreviewWidget.state` это `@property`, но вызывался как метод: `TypeError`, VNC не возобновлялся при смене IP, трейсбек при каждой смене темы | `gui/cash_session_widget.py` | `tests/test_vnc_state_property.py` |
| `SessionManager._vnc_procs` нигде не заполнялся: `kill_vnc` и `kill_all_vnc` работали с пустым словарём, просмотрщики переживали закрытие вкладки | `gui/session_manager.py`, `builtin/vnc/vnc_preview.py` | `tests/test_vnc_process_tracking.py` |
| Кэш маппинга инвалидировался сравнением только путей: правки `data/usb_id_mapping.json` не подхватывались до перезапуска, при отсутствующем файле читалось и логировалось на каждом вызове | `core/info/collectors/_usb_mapper.py` | `tests/test_usb_mapping_cache.py` |
| `disconnect()` на результате `Signal.connect()`: `AttributeError` при каждом закрытии справки, `super().closeEvent()` не доходил | `gui/dialogs/help_dialog.py` | `tests/test_help_dialog_theme_unsubscribe.py` |
| `payment_ranks` и `drawer_close` отсутствовали в снапшоте, `ALL_SECTIONS` и `_SECTIONS`: коллекторы не собирались, проверки молча ничего не делали | `core/info/info_manager.py`, `core/info/rules.py` | `tests/test_diagnostic_checks.py` |
| `disconnect()`/`abort()` без `try/finally`: обрыв SSH мешал закрытию БД, неудача закрытия БД теряла ссылку на живое соединение, фоновая задача не отменялась | `core/session.py` | `tests/test_session_teardown.py` |
| DB Viewer: воркеры экспорта и импорта CSV не сохранялись, панель уничтожала их во время работы, `qFatal` → `abort()` без трассировки. То же в панелях таблиц и SQL-консоли | `builtin/db_viewer/data_panel.py`, `tables_panel.py`, `sql_console.py`, `widget.py` | `tests/test_db_viewer_worker_lifetime.py` |
| «Отмена» в настройках стирала пароли: очистка писалась в `settings.json` сразу, а `save()` при отмене не вызывается | `gui/dialogs/settings/tab_connection.py` | `tests/test_settings_password_clear.py` |
| Пункты меню настроек наползали: `min-height` и `margin` в QSS `QListWidget::item` не учитываются Qt при раскладке | `gui/dialogs/settings/settings_dialog.py` | `tests/test_settings_menu_layout.py` |
| Снимок клался в кэш при полном провале сбора: обрыв SSH отравлял кэш на `info_cache_ttl`, кнопка «Переподключить» не появлялась | `core/info/info_manager.py` | `tests/test_info_collection_defects.py` |
| Статус секции `COMPLETE` при записанной коллектором `*_error`: зелёная секция с текстом ошибки | `core/info/info_manager.py` | там же |
| Сбойный TOML-коллектор проглатывался двумя `except: pass`, причину найти было негде | `core/info/info_manager.py` | там же |
| `TypeDetector.reload()` не вызывался, реестр мемоизировал коллекторы: правка `detection/*.toml` не действовала до перезапуска | `core/info/registry.py`, `core/info/collectors/cash_type.py`, `core/info/info_manager.py` | `tests/test_detection_hot_reload.py` |
| TOFU дописывал по идентичной строке на каждую попытку подбора пароля | `core/ssh.py` | `tests/test_ssh_tofu_dedup.py` |
| `fire-and-forget` задачи в 11 местах без ссылки: задача могла быть собрана сборщиком мусора, исключение терялось. Глобальный `RUF006` маскировал случаи | `infrastructure/task_runner.py` (новый), `gui/toolbar.py`, `tab_manager.py`, `prefetch.py`, `pyproject.toml` | `tests/test_background_tasks.py` |
| CashSCP: `session.shutdown()` в GUI-потоке, до 7 с заморозки на вкладку, `deleteLater()` не вызывался | `builtin/file_manager/gui/window.py` | `tests/test_cashscp_close_tab.py` |
| Встроенный VNC не переподключался после обрыва SSH: флаг `_vnc_resume` выставлялся только при смене IP, автопереподключения по восстановлению связи не было вовсе | `gui/cash_session_widget.py`, `gui/session_manager.py` | `tests/test_vnc_auto_reconnect.py` |
| Запятая в поле IP не превращалась в точку при смене адреса в вкладке | `gui/ip_input.py` (новый), `gui/cash_session_widget.py`, `gui/dialogs/add_cash_dialog.py` | `tests/test_ip_comma_to_dot.py` |
| Тесты писали в настоящий `data/` и `logs/`: `ConfigManager` кэширует путь в синглтоне, `get_logger()` берёт путь при импорте. Пароли подключения были затёрты значениями из теста | `tests/conftest.py` | изоляция проверяется сравнением хэша |
| Drag & drop файла на вкладку: отправка на кассу в фоне через CashSCP, прогресс и уведомление | `gui/cash_session_widget.py` | `tests/test_tab_drop_upload.py` |

Попутно убраны безгласные `except Exception: pass`, скрывавшие поломку
диагностики: теперь сбой проверки пишется в лог с её `id` и именем типа
кассы.

Отдельно про инфраструктуру: `data/` не отслеживается git, и рабочие файлы
(`usb_id_mapping.json`, `port_mapping.json`, `known_hosts`, `settings.json`)
восстановить из истории нельзя. Стоит подумать про резервную копию `data/`
при сборке или перед обновлением.

---

## Открытые дефекты

| Дефект | Файл | Признак |
|---|---|---|
| При первом контакте открывается два SSH-соединения подряд: записать ключ хоста, затем проверить. Сервер TinyCore серию подключений не принимает, на новой кассе «Тиникор» подключение может упасть | `core/ssh.py` | В журнале `First contact with ...: host key recorded, reconnecting with verification`, следом `SSH timeout` |
| Тот же разрыв в `TimeoutError` завершает перебор паролей сразу, без повторов | `core/ssh.py` | `SSH timeout connecting to ...` при живом хосте |

## Найдено на кассе «Тиникор» 2026-09-30

Проверка на 172.18.105.69 (TinyCore Linux) выявила три поломки подряд, каждая
ломала перетаскивание файлов по отдельности. На убунту-кассах они не
проявлялись.

| Симптом | Причина | Файл | Тест |
|---|---|---|---|
| Отправка обрывается сообщением «SFTP не поддерживается» | Путь загрузки был связан напрямую с `SftpBackend`; касса отвечает `SFTPConnectionLost` | `gui/cash_session_widget.py` | `tests/test_drop_upload_transport.py` |
| Любой файл с пробелом в имени не переносится: `scp: ambiguous target`. Переименование при занятом имени падает всегда, потому что сервис даёт копии `имя (1).расширение` | `asyncssh` собирает `scp -t <путь>` сам и пробел не экранирует | `builtin/file_manager/backends.py` | `tests/test_scp_path_quoting.py` |
| Перед отправкой висит `test -e` до таймаута | Сессионное соединение к этому моменту исчерпано: сборщики открыли около тридцати каналов, на TinyCore новые перестают подтверждаться | `gui/cash_session_widget.py` | `tests/test_drop_upload_transport.py` |
| Второе перетаскивание подряд не проходит | Сервер TinyCore не принимает серию подключений подряд | `gui/cash_session_widget.py` | `tests/test_drop_upload_transport.py` |

Отдельно: переименование при занятом имени сначала проверялось неверно —
читалось поле `exit_status`, тогда как в `CommandResult` оно называется
`exit_code`, и имя всегда считалось свободным. Тесты повторяли ту же
опечатку в фейке, поэтому проверяли не код. Фейк собирает настоящий
`CommandResult`, отдельный тест сторожит имя поля.

Правило выбора транспорта вынесено в `build_remote_backend` и общее для CLI
файлового менеджера и для перетаскивания; отправка идёт по отдельному
соединению с тремя попытками и паузами 2.5 и 5 секунд.

Проверено на кассе: первое перетаскивание даёт `report.txt`, второе —
`report (1).txt` без затирания оригинала.

Если дефект всё же найден, заводить его здесь по образцу: краткая суть,
файл и строка, признак по которому видно, что баг вернулся, приоритет.

---

## Доработка после текущих правок

Пользователь описал доработку 2026-09-30 и просит выполнить её после
текущих исправлений. Формулировок по каждой проверке он пришлёт отдельно,
поэтому здесь зафиксированы само требование и факт, который его ограничивает.

### Кнопка «Исправить» у найденной проблемы

Моментальное исправление проблем на кассе при сборе коллекторов. На примере
проверки денежного ящика: если проблема обнаружена, рядом с ошибкой или справа
появляется кнопка «Исправить», и по нажатию выполняется скрипт, убирающий
ошибку. Сейчас коллектор только читает состояние и ничего не пишет, запись
выполняет скрипт с кассы, поэтому исправление обязано быть отдельным
действием с подтверждением, а не частью сбора: панель обновляется сама, по TTL
кэша и по кнопке «Обновить», и запись в боевую базу без участия оператора
недопустима. По каждой проверке детализация поступит отдельно.

Тем же требованием пользователь просит переделать сами проверки так, чтобы в
тексте проблемы было видно, что именно и как исправлять.

### Факт, найденный разбором: скрипт исправления пишет в базу

| Что | Где | Следствие |
|---|---|---|
| `/home/tc/storage/drawer.sql` выполняет `update sales_management_properties set property_value = 'false' where property_key = 'retailOnlyDrawerClose'` | боевая касса 172.17.185.1 | скрипт пишет в боевую базу, поэтому команда проверки обязана остаться `SELECT`-ом |

Коллектор этот скрипт выполнять не должен, и запрет закреплён в коде:
`assert_read_only` в `core/info/collectors/_psql.py` отклоняет `-f` и `\i` при
сборке команды проверки (тест — `tests/test_psql_collectors.py::test_guard_catches_file_flag_and_write`).
Кнопка «Исправить» — отдельное осознанное действие, и она не должна обходить
этот запрет молча: запуск по нажатию, с подтверждением и с записью в журнал.
