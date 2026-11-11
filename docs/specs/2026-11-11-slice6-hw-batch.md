# Кусок 6: батчинг HW-коллекторов (keyboard/display/scanner/scales)

Дата: 2026-11-11
Супер-документ: docs/specs/2026-11-09-hybrid-rust-port-design.md
Паттерн: probe из куска 5 (один shell-скрипт вместо серии exec).

## Границы

Четыре POS-секции повторяют один и тот же паттерн: `cat` XML через
отдельный execute, затем (scanner/scales) листинг /sys/bus/usb/devices
**на каждое устройство**. Скрипт-батч в ядре отдаёт все файлы между
маркерами плюс USB-дерево одним блоком; разбор XML остаётся в Python
(ET/regex без изменений), меняется только источник текста. Модель волн
сохраняется: секции независимы, каждая делает один execute батча;
кросс-секционного кэша нет (решение куска 5).

## Что в ядре (cc-info, std only)

- `batch::hw_script()` — скрипт: маркеры `===CC4HW:<key>===` /
  `===CC4HW:END===`, cat пяти файлов (keyboard, display, scanner,
  три варианта scales — порядок паритетен `_XML_PATHS`), USB-листинг
  (тот же цикл, что в `_usb_mapper.check_usb_connected`), финальный
  `exit 0` — отказ любого cat не роняет батч.
- `batch::parse_sections(&str) -> HashMap<&'static str, String>` —
  разрез по маркерам, пустые секции — пустые строки.

## Что остаётся в Python

- Разбор XML (ET с namespace у keyboard, regex у display/scanner/scales),
  `_collect_from_db` у scanner/scales, friendly-fallback имён,
  AliasManager/InfoField — без изменений.
- `check_usb_connected` получает опциональный `found_ids` (предзаполненный
  из батча) — сигнатура расширяемая, старые вызовы не ломаются.
- `_hw_batch.py`: `read_hw_batch(session) -> dict[str, str]` — один
  execute + разбор мостом; сбой execute → пустой словарь (секции
  отрабатывают «файл не найден», как раньше).

## Контракты

- execute == 1 на коллектор (счётчик в тесте), usb-листинг — 0
  дополнительных exec при любом числе устройств.
- Сбой батча не роняет секции: те же сообщения об ошибках, что и при
  недоступном файле.
- Ключи маркеров дублируются в Python; паритет закреплён тестом.
- Визуал и функционал секций не меняются: те же поля info.
