"""Протокольный слой VNC: пресеты глубины цвета, команды, состояния, keysym.

Чистые данные и функции без Qt-виджетов: их потребляют и worker (фоновый
поток), и виджеты. Отдельный модуль держит RFB-механику подальше от GUI.
"""

from __future__ import annotations

import logging
from dataclasses import dataclass

from PySide6.QtCore import Qt

from cashcontrol.infrastructure.config_manager import ConfigManager

logger = logging.getLogger("cashcontrol.builtin.vnc.protocol")

# ── Colour-depth presets ───────────────────────────────────────────────────

@dataclass(frozen=True, slots=True)
class _DepthPreset:
    """Wire pixel format requested from the RFB server."""

    label: str
    tooltip: str
    bpp: int
    depth: int
    true_colour: int
    r_max: int
    g_max: int
    b_max: int
    r_shift: int
    g_shift: int
    b_shift: int


_DEPTH_PRESETS: tuple[_DepthPreset, ...] = (
    _DepthPreset(
        "8 бит",
        "8 бит — минимальный трафик\nИндексированный цвет (256 цветов)",
        8, 8, 0, 0, 0, 0, 0, 0, 0,
    ),
    _DepthPreset(
        "16 бит",
        "16 бит — сниженный трафик\nRGB565 (65536 цветов)",
        16, 16, 1, 31, 63, 31, 11, 5, 0,
    ),
    _DepthPreset(
        "32 бит",
        "32 бит — полное качество\nRGB True Color (по умолчанию)",
        32, 24, 1, 255, 255, 255, 16, 8, 0,
    ),
)
_DEFAULT_DEPTH_IDX = 2  # 32 бит


# ── Pointer wheel button masks (RFB buttons 4/5) ───────────────────────────

_WHEEL_UP_MASK = 8
_WHEEL_DOWN_MASK = 16


def _configured_vnc_port() -> int:
    """Порт VNC из настроек. Единый источник правды для всех потребителей.

    Раньше порт жил в двух местах с разными значениями: встроенный просмотр
    держал константу 5900, внешний клиент и проверка готовности читали
    настройки. При нестандартном порте они разъезжались.
    """
    try:
        return int(ConfigManager().settings.connection.vnc_port)
    except Exception:
        logger.warning("[VNC] порт из настроек недоступен, беру 5900")
        return 5900


def _x11vnc_cmd(port: int) -> str:
    """Команда запуска x11vnc на заданном порту.

    Порт подставляется в команду, а не сидит в константе: сервер должен
    подняться на том же порту, куда подключается и встроенный просмотр, и
    внешний клиент.
    """
    return (
        "X11VNC=$(which x11vnc 2>/dev/null "
        "|| ls /usr/local/bin/x11vnc /usr/bin/x11vnc 2>/dev/null | head -1); "
        "[ -z \"$X11VNC\" ] && exit 1; "
        "DISP=$(w -h 2>/dev/null | awk '{print $3}' | grep -m1 ^: || echo :0); "
        "sudo killall x11vnc 2>/dev/null; sleep 0.3; "
        "nohup \"$X11VNC\" -display \"$DISP\" -forever -shared -bg "
        f"-listen 0.0.0.0 -rfbport {int(port)} -nopw "
        "</dev/null >/dev/null 2>&1 &"
    )


_VNC_START_DELAY = 5.0

# Сколько ждать, пока x11vnc начнёт слушать порт после запуска. Это ожидание
# готовности, а не решение «нужно ли запускать»: команда выполняется всегда.
_SERVER_READY_TIMEOUT = 10.0


# ══════════════════════════════════════════════════════════════════════════════
# INTERNAL STATES / COMMANDS
# ══════════════════════════════════════════════════════════════════════════════

class _ConnState:
    DISCONNECTED = 0
    CONNECTING = 1
    CONNECTED = 2
    ERROR = 3


class _Cmd:
    DISCONNECT = 0
    KEY_EVENT = 1
    POINTER_EVENT = 2
    FULL_UPDATE = 3
    SET_DEPTH = 4


class _VNCError(RuntimeError):
    """A user-presentable RFB protocol or connection error."""


class _WorkerStoppedError(Exception):
    """Internal non-error path used when the GUI asks a worker to stop."""


_QT_KEYSYM: dict[int, int] = {
    Qt.Key.Key_Escape: 0xFF1B,
    Qt.Key.Key_Tab: 0xFF09,
    Qt.Key.Key_Backspace: 0xFF08,
    Qt.Key.Key_Return: 0xFF0D,
    Qt.Key.Key_Enter: 0xFF8D,
    Qt.Key.Key_Delete: 0xFFFF,
    Qt.Key.Key_Home: 0xFF50,
    Qt.Key.Key_End: 0xFF57,
    Qt.Key.Key_Left: 0xFF51,
    Qt.Key.Key_Up: 0xFF52,
    Qt.Key.Key_Right: 0xFF53,
    Qt.Key.Key_Down: 0xFF54,
    Qt.Key.Key_PageUp: 0xFF55,
    Qt.Key.Key_PageDown: 0xFF56,
    Qt.Key.Key_Shift: 0xFFE1,
    Qt.Key.Key_Control: 0xFFE3,
    Qt.Key.Key_Alt: 0xFFE9,
    Qt.Key.Key_F1: 0xFFBE,
    Qt.Key.Key_F2: 0xFFBF,
    Qt.Key.Key_F3: 0xFFC0,
    Qt.Key.Key_F4: 0xFFC1,
    Qt.Key.Key_F5: 0xFFC2,
    Qt.Key.Key_F6: 0xFFC3,
    Qt.Key.Key_F7: 0xFFC4,
    Qt.Key.Key_F8: 0xFFC5,
    Qt.Key.Key_F9: 0xFFC6,
    Qt.Key.Key_F10: 0xFFC7,
    Qt.Key.Key_F11: 0xFFC8,
    Qt.Key.Key_F12: 0xFFC9,
}


def _depth_preset(idx: int) -> _DepthPreset:
    """Return a preset and fail early instead of indexing a magic tuple."""
    if not 0 <= idx < len(_DEPTH_PRESETS):
        raise ValueError(f"Неизвестный индекс глубины VNC: {idx}")
    return _DEPTH_PRESETS[idx]


def _qt_to_keysym(key: int, text: str, mods: Qt.KeyboardModifier) -> int:
    if key in _QT_KEYSYM:
        return _QT_KEYSYM[key]
    if text and len(text) == 1:
        code = ord(text[0])
        if 0x20 <= code <= 0xFF:
            return code
        if code > 0xFF:
            return 0x01000000 | code
    if Qt.Key.Key_A <= key <= Qt.Key.Key_Z:
        return key if (mods & Qt.KeyboardModifier.ShiftModifier) else key + 32
    if Qt.Key.Key_0 <= key <= Qt.Key.Key_9:
        return key
    return 0

