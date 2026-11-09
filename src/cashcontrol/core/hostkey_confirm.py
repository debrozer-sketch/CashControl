"""Подтверждение доверия ключу хоста при первом контакте (TOFU).

Ядро не знает про Qt: до этого ключ хоста при первом подключении писался
в ``data/known_hosts`` молча, и пароль уходил в ещё не подтверждённую
сессию. Теперь ``core/ssh.py`` перед записью ключа спрашивает
async-обработчик, зарегистрированный через ``set_handler``. Обработчик
показывает диалог с fingerprint (см. ``gui.feedback.confirm_host_key``);
connect() живёт в qasync-цикле, поэтому обычного ``exec()`` там звать
нельзя — ответы диалоги отдают через future.

Graceful fallback. Обработчик может отсутствовать: тесты идут без
QApplication, а запуск без интерфейса вообще не предполагает, что есть
кому показывать диалог. В этом случае подключение не ломается: ключ
доверяется автоматически, а решение фиксируется в журнале аудита
(``host_key_auto_trusted``, detail=``no_ui``) — потерять факт
автоматического доверия конструктивно нельзя. Отключить спрашивание
целиком можно настройкой ``connection.ssh_confirm_first_key``.
"""

from __future__ import annotations

from collections.abc import Awaitable, Callable
from dataclasses import dataclass
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    import asyncssh

Handler = Callable[["HostKeyInfo"], Awaitable[bool]]


@dataclass(frozen=True)
class HostKeyInfo:
    """Данные ключа хоста для показа пользователю."""

    host: str
    port: int
    algorithm: str
    bits: int | None
    fingerprint: str


_handler: Handler | None = None


def set_handler(handler: Handler | None) -> None:
    """Зарегистрировать (или снять) async-обработчик подтверждения."""
    global _handler
    _handler = handler


def get_handler() -> Handler | None:
    """Текущий обработчик или None (headless/тесты)."""
    return _handler


def _key_bits(key: asyncssh.SSHKey) -> int | None:
    """Размер ключа в битах, если его можно определить честно.

    asyncssh размер напрямую не отдаёт: ed25519 — всегда 256, ecdsa
    кодирует кривую в имени алгоритма, у RSA размер берётся из pyca-ключа
    (cryptography). Когда ни один путь не сработал, возвращается None и
    диалог показывает ключ без размера, а не выдуманное число.
    """
    algorithm = key.get_algorithm()
    if algorithm == "ssh-ed25519":
        return 256
    if algorithm.startswith("ecdsa-sha2-nistp"):
        with_value = algorithm.rsplit("nistp", 1)[-1]
        if with_value.isdigit():
            return int(with_value)
    pyca = getattr(key, "pyca_key", None)
    size = getattr(pyca, "key_size", None)
    return int(size) if size else None


def build_info(key: asyncssh.SSHKey, host: str, port: int) -> HostKeyInfo:
    """Собрать данные ключа для диалога и журнала.

    Fingerprint — в формате OpenSSH (``SHA256:...``), какой отдаёт сам
    asyncssh, чтобы пользователь мог сверить его с ``ssh-keygen -l``.
    """
    return HostKeyInfo(
        host=host,
        port=port,
        algorithm=key.get_algorithm(),
        bits=_key_bits(key),
        fingerprint=key.get_fingerprint("sha256"),
    )
