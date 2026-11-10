"""Фасад VNC над cashcore: события-словари моста -> Python.

Тонкий слой: никаких сокетов и протокола, только life-cycle и
удобные типы для GUI. Блокирующий start() вызывается из рабочего
потока, poll() — из qasync-таймера.
"""

from __future__ import annotations

from dataclasses import dataclass, field

try:  # собранный мост (release)
    from cashcontrol.core.native import cashcore
except ImportError as exc:  # pragma: no cover - окружение без .pyd
    cashcore = None
    _IMPORT_ERROR = exc


@dataclass
class RectPatch:
    """Прямоугольник кадра в RGBA8888, готовый к QImage."""

    x: int
    y: int
    width: int
    height: int
    rgba: bytes


@dataclass
class VncFrame:
    patches: list[RectPatch] = field(default_factory=list)


def is_available() -> bool:
    """True, если собранный мост импортировался."""
    return cashcore is not None


class VncSession:
    """Обёртка над cashcore.VncSession; те же вызовы, событие — dict."""

    def __init__(self) -> None:
        if cashcore is None:  # pragma: no cover
            raise ImportError(
                "cashcore.pyd не собран: cargo build --release в native/"
            ) from _IMPORT_ERROR
        self._session = cashcore.VncSession()

    def start(self, host: str, port: int, depth: str) -> None:
        """Подключиться (блокирует до рукопожатия, максимум 5 с)."""
        self._session.start(host, port, depth)

    def poll(self) -> dict | None:
        return self._session.poll()

    def send_pointer(self, x: int, y: int, mask: int) -> None:
        self._session.send_pointer(x, y, mask)

    def send_key(self, keysym: int, down: bool) -> None:
        self._session.send_key(keysym, down)

    def set_depth(self, depth: str) -> None:
        self._session.set_depth(depth)

    def close(self) -> None:
        self._session.close()
