"""Dataclass ↔ dict helpers replacing pydantic v2 (кусочек 10).

`from_dict` повторяет поведение `BaseModel.model_validate`: неизвестные
ключи игнорируются, отсутствующие берутся из default/default_factory,
list приводится к set для set-полей, строки — к StrEnum и datetime.
`to_dict` повторяет `model_dump` / `model_dump_json`: mode="json"
даёт значения, пригодные для json.dumps (datetime → isoformat,
StrEnum → value), exclude_none выкидывает None-поля.

Ошибки типов выбрасывают ValueError/TypeError — ConfigManager уже
строит восстановление на любом исключении при загрузке настроек.
"""

from __future__ import annotations

import dataclasses
import enum
from datetime import datetime
from typing import Any, get_args, get_origin, get_type_hints


def from_dict[S](cls: type[S], data: Any) -> S:
    """Build a dataclass instance from a (possibly partial) dict."""
    if not isinstance(data, dict):
        raise ValueError(f"ожидался словарь для {cls.__name__}, получен {type(data).__name__}")
    hints = get_type_hints(cls)
    kwargs: dict[str, Any] = {}
    for f in dataclasses.fields(cls):
        if f.name not in data:
            continue
        kwargs[f.name] = _coerce(hints.get(f.name, Any), data[f.name])
    return cls(**kwargs)


def _coerce(hint: Any, value: Any) -> Any:
    if value is None or hint is Any:
        return value
    origin = get_origin(hint)

    if origin is set:
        return {_coerce(get_args(hint)[0], item) for item in value}

    # list/dict/tuple/Union и любые параметризованные подсказки — как есть
    if origin is not None:
        return value

    if isinstance(hint, type) and issubclass(hint, enum.Enum):
        if isinstance(value, hint):
            return value
        if isinstance(value, str):
            try:
                return hint(value)
            except ValueError:
                return hint[value]
        raise ValueError(f"не могу привести {value!r} к {hint.__name__}")

    if hint is datetime and isinstance(value, str):
        return datetime.fromisoformat(value)

    if dataclasses.is_dataclass(hint) and isinstance(hint, type):
        return from_dict(hint, value)

    if isinstance(hint, type) and not isinstance(value, hint):
        if isinstance(value, bool) and hint is not bool:
            raise ValueError(f"тип bool не совместим с {hint.__name__}")
        return hint(value)

    return value


def to_dict(
    obj: Any,
    *,
    mode: str = "python",
    exclude_none: bool = False,
) -> Any:
    """Convert a dataclass tree to plain dict/list primitives."""
    if obj is None or isinstance(obj, (str, int, float, bool)):
        return obj
    if dataclasses.is_dataclass(obj) and not isinstance(obj, type):
        result: dict[str, Any] = {}
        for f in dataclasses.fields(obj):
            value = getattr(obj, f.name)
            if exclude_none and value is None:
                continue
            result[f.name] = to_dict(value, mode=mode, exclude_none=exclude_none)
        return result
    if isinstance(obj, enum.Enum):
        return obj.value if mode == "json" else obj
    if isinstance(obj, datetime):
        if mode == "json":
            return obj.isoformat()
        return obj
    if isinstance(obj, (list, tuple, set, frozenset)):
        return [
            to_dict(item, mode=mode, exclude_none=exclude_none) for item in obj
        ]
    if isinstance(obj, dict):
        return {
            key: to_dict(value, mode=mode, exclude_none=exclude_none)
            for key, value in obj.items()
        }
    if mode == "json" and hasattr(obj, "__fspath__"):
        return str(obj)
    if callable(getattr(obj, "as_dict", None)):
        return obj.as_dict()
    raise TypeError(f"не сериализуется: {type(obj).__name__}")
