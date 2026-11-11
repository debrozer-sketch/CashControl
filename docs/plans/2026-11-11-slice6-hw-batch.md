# План куска 6: батчинг HW-коллекторов

Дата: 2026-11-11
Спека: docs/specs/2026-11-11-slice6-hw-batch.md
Ветка: slice6-batch

## Задача 1: cc-info batch (скрипт + разрез маркеров)

- [ ] failing Rust-тесты batch.rs: скрипт содержит все пять cat-путей,
  usb-цикл, маркеры, exit 0; parse: секции вырезаются, пустой файл —
  пустая секция, нет маркеров — пустая карта, спецсимволы в XML
  сохраняются; неизвестные маркеры игнорируются.
- [ ] реализация batch.rs; `cargo test -p cc-info`, clippy.
- [ ] мост: `info_build_hw_batch()`, `info_parse_hw_batch(stdout)`;
  failing pytest test_info_bridge.py → зелёный.
- [ ] коммит `feat(info): hw batch script (keyboard/display/scanner/scales + usb, N exec -> 1)`.

## Задача 2: коллекторы на батч

- [ ] failing pytest: _hw_batch.read_hw_batch (1 execute, сбой → {}),
  паритет ключей Python/kernel; keyboard/display/scanner/scales читают
  свою секцию; scanner/scales usb-проверка из батча (0 доп. exec);
  сбой execute → прежние тексты ошибок секций.
- [ ] реализация: _hw_batch.py + правка четырёх коллекторов +
  опциональный found_ids в check_usb_connected.
- [ ] полный pytest зелёный, ruff; коммит `feat(info): hw collectors on kernel batch`.

## Задача 3: живая проверка + закрытие

- [ ] headless .1 (tinycore) и .97 (ubuntu): батч 1 exec, значения
  секций совпадают со старым путём (прямые cat).
- [ ] merge в master; AGENTS.md; GUI-проверка пользователем.
