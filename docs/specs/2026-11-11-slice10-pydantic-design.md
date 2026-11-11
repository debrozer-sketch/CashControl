# Кусок 10: pydantic → dataclasses (−8 MB из dist)

Дата: 2026-11-11. Предыдущий: `2026-11-11-slice9-fernet-design.md` (закрыт).

## Цель
Убрать `pydantic` + `pydantic_core` + `annotated_types` + `typing_inspection`
из dist (суммарно ~8 MB: 5.9 MB pydantic_core, 108 файлов pydantic в zip).
Фасад не «тоньше не бывает»: модели — чистые dataclasses stdlib.

## Съёмка потребления (все точки, по rg)
| Файл | Что используется |
|---|---|
| `infrastructure/config_manager.py` | BaseModel×6, Field(default_factory), `model_validate`, `model_dump_json(indent=2, exclude_none=True)` |
| `core/cash_types/models.py` | BaseModel×3, Field(default_factory), `cls(**payload)`, `model_dump()` |
| `builtin/file_manager/models.py` | BaseModel×4 (только контейнеры данных + property) |
| `builtin/file_manager/service.py` | BaseModel×2, Field(default_factory) |
| `builtin/file_manager/cli.py` | `model_dump(mode="json")` ×2 |
| `gui/dialogs/help_content.py:466` | упоминание в таблице справки |

Валидаторы/aliases/ConfigDict НЕ используются. coercions, на которые
опирается код: `list → set[str]` (CashTypeDefinition.features из TOML),
отсутствующие ключи → дефолты, лишние ключи → игнор (pydantic v2
default-модели их отбрасывает).

## Дизайн
Один вспомогательный модуль `infrastructure/dc_models.py`:

- `from_dict(cls, data)` — рекурсивный конструктор dataclass из dict:
  неизвестные ключи молча игнорируются, отсутствующие берутся из
  default/default_factory, `list → set` для set-полей, строка → StrEnum
  для enum-полей, ISO-строка → datetime. Вложенные dataclass-поля
  обрабатываются рекурсивно; dict/list остаются сырыми (Any-поля).
- `to_dict(obj, mode="python"|"json", exclude_none=False)` — обратное:
  dataclass → dict, datetime → isoformat (mode="json"), StrEnum → value,
  None-поля при exclude_none пропускаются.
- Ошибка восстановления типа → ValueError → ConfigManager уже ловит
  исключение и уходит в `_recover_after_corruption` (поведение
  сохраняется: битый settings.json → .corrupt/.bak/дефолты).

Модели: `@dataclass` (без slots — pydantic-объекты были обычными,
экземпляры мутабельны и везде передаются по ссылке). `Field(default_factory=X)`
→ `field(default_factory=X)`.

## Контракт (не менять)
- `settings.json` формат байт-в-байт: тот же ключевой состав,
  indent=2, unicode без \u-экранирования (model_dump_json так писал),
  None-поля не пишутся.
- Классы и их публичные поля/методы остаются на тех же именах
  (ConnectionSettings, ..., CashTypeDefinition.from_toml, merged_dict).

## Задачи
1. `dc_models.py` + юнит-тесты (set-coercion, enum, datetime,
   unknown/missing keys, exclude_none, mode="json").
2. config_manager.py: модели → dataclasses, validate/save через
   from_dict/to_dict; JSON-дамп — `json.dumps(..., ensure_ascii=False)`.
3. cash_types/models.py: dataclasses, from_toml — from_dict,
   merged_dict — to_dict.
4. file_manager/models.py + service.py: dataclasses; cli.py — to_dict(mode="json").
5. help_content.py: "pydantic" → "dataclasses (stdlib)".
6. pyproject: pydantic из зависимостей. build_dist SKIP_PKGS +=
   pydantic, pydantic_core, annotated_types, typing_inspection.
7. Ruff + полный pytest + dist-сборка (−8 MB) + dist-проверка:
   python dist'а грузит настройки и сохраняет их; сравнение с
   эталонным settings.json до/после.

## Не-цели
- Не переносить модели в Rust-ядро (это данные питон-фасада).
- Не добавлять валидацию сверх текущей (её и не было).
- typing_extensions остаётся, если импортируется другими пакетами
  (проверка на сборке).
