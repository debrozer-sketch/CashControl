"""TOFU-подключение файлового менеджера: сборка kwargs, доверие первому ключу."""

from __future__ import annotations

import contextlib
import hashlib
import logging
from pathlib import Path
from typing import TYPE_CHECKING, Any

import asyncssh

from cashcontrol.builtin.file_manager.known_hosts import (
    HostKeyStore,
    migrate_legacy_known_hosts,
)
from cashcontrol.builtin.file_manager.models import (
    HostKeyMismatchError,
    RemoteAuthError,
    RemoteConnectionError,
    RemoteFilesError,
)
from cashcontrol.infrastructure.audit_logger import audit_log

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from cashcontrol.core.hostkey_confirm import HostKeyInfo

    HostKeyConfirmHandler = Callable[[HostKeyInfo], Awaitable[bool]]

logger = logging.getLogger("cashcontrol.builtin.file_manager.ssh_connect")

# Order matters: ed25519 first, then ecdsa, then RSA (with the modern
# SHA-2 variants before the legacy ssh-rsa for older TinyCore sshd).
SERVER_KEY_ALGS = ("ssh-ed25519", "ecdsa-sha2-nistp256", "rsa-sha2-512", "rsa-sha2-256", "ssh-rsa")


def build_connect_kwargs(
    *,
    host: str,
    port: int,
    username: str,
    password: str | None,
    key_file: str | None,
    timeout: float,
    known_hosts: str | Path | None,
) -> dict[str, Any]:
    """Build asyncssh.connect() keyword arguments from plain parameters."""
    if not password and not key_file:
        raise RemoteAuthError("Для аутентификации нужен пароль или файл ключа")
    kwargs: dict[str, Any] = {
        "host": host,
        "port": port,
        "username": username,
        "server_host_key_algs": SERVER_KEY_ALGS,
        "known_hosts": str(known_hosts) if known_hosts is not None else None,
        "connect_timeout": timeout,
    }
    if password:
        kwargs["password"] = password
    if key_file:
        kwargs["client_keys"] = [str(Path(key_file).expanduser())]
    return kwargs


def translate_connect_error(exc: BaseException) -> RemoteFilesError:
    """Map an asyncssh connection failure onto a typed Remote Files error."""
    if isinstance(exc, asyncssh.HostKeyNotVerifiable):
        return HostKeyMismatchError(
            "Ключ хоста не совпадает с сохранённым; проверьте идентификацию сервера"
        )
    if isinstance(exc, asyncssh.PermissionDenied):
        return RemoteAuthError(f"Не удалось пройти аутентификацию: {exc}")
    if isinstance(exc, (TimeoutError, OSError, asyncssh.Error)):
        return RemoteConnectionError(str(exc))
    return RemoteFilesError(str(exc))


async def _confirm_first_key(
    key: asyncssh.SSHKey,
    host: str,
    port: int,
    handler: HostKeyConfirmHandler | None,
    confirm_first_key: bool | None = None,
) -> bool:
    """Доверять ли ключу хоста при первом контакте.

    Приоритет: явный ``confirm_first_key=False`` (настройка пользователя —
    автодоверие с записью в аудит), затем явный handler вызывающего, затем
    приложенческий из ``core.hostkey_confirm`` (его регистрирует GUI). Без
    обработчика — headless и тесты — ключ доверяется автоматически:
    подключение без интерфейса не должно ломаться, а решение остаётся
    наблюдаемым в логах. Значение настройки тянется вызывающим (GUI-слой
    файлового менеджера): сам модуль ConfigManager не импортирует.
    """
    from cashcontrol.core import hostkey_confirm

    if confirm_first_key is False:
        info = hostkey_confirm.build_info(key, host, port)
        logger.info(
            "Подтверждение отключено настройкой: ключ %s записывается "
            "автоматически (%s)", info.fingerprint, host,
        )
        audit_log(
            action_type="connection",
            action_name="host_key_auto_trusted",
            target=host,
            result="trusted",
            detail=f"setting_off {info.algorithm} {info.fingerprint}",
        )
        return True

    ask = handler if handler is not None else hostkey_confirm.get_handler()
    if ask is None:
        logger.info(
            "Подтверждение ключа хоста недоступно (headless): %s доверен автоматически",
            host,
        )
        return True
    return bool(await ask(hostkey_confirm.build_info(key, host, port)))


async def _probe_host_key(
    *,
    host: str,
    port: int,
    username: str,
    timeout: float,
) -> asyncssh.SSHKey:
    """Достать ключ сервера БЕЗ отправки пароля.

    Прежний порядок (dial с ``known_hosts=None`` и паролем, вопрос
    после аутентификации) отправлял пароль серверу, чья личность ещё
    не подтверждена: человек-посередине получал секрет до диалога.
    Зонд проходит рукопожатие с пустым набором доверенных ключей —
    asyncssh запрашивает решение у клиента до аутентификации, — запоминает
    ключ и завершается закономерным ``PermissionDenied``: аутентифицироваться
    ему нечем (ни пароля, ни ключей, ни агента).
    """

    class _CaptureClient(asyncssh.SSHClient):
        def validate_host_public_key(self, host, addr, port, key):
            capture["key"] = key
            return True

    capture: dict = {"key": None}
    kwargs: dict[str, Any] = {
        "host": host,
        "port": port,
        "username": username,
        "server_host_key_algs": SERVER_KEY_ALGS,
        # Функция-матчер: «нет доверенных ключей», но с вызовом
        # validate_host_public_key. Пустая строка/байты заставили бы
        # asyncssh подставить глобальный ~/.ssh/known_hosts пользователя.
        "known_hosts": lambda host, addr, port: ([], [], []),
        "client_keys": [],
        "agent_path": "",
        "client_factory": _CaptureClient,
        "connect_timeout": timeout,
    }
    with contextlib.suppress(asyncssh.PermissionDenied):
        # ожидаемый итог: аутентифицироваться зонду нечем
        await asyncssh.connect(**kwargs)
    key = capture["key"]
    if key is None:
        raise HostKeyMismatchError(f"Сервер {host} не предъявил ключ хоста")
    return key


async def connect_with_tofu(
    *,
    host: str,
    port: int = 22,
    username: str = "root",
    password: str | None = None,
    key_file: str | None = None,
    known_hosts: str | Path | None = None,
    timeout: float = 15.0,
    hostkey_store: HostKeyStore | None = None,
    host_key_confirm: HostKeyConfirmHandler | None = None,
    confirm_first_key: bool | None = None,
) -> asyncssh.SSHClientConnection:
    """Connect with first-contact host key recording; then reconnect verifying.

    On every new host the key is recorded into the store and the session is
    re-established with verification enabled (trust-on-first-use). Before the
    recording the key is offered to the user: either through the explicit
    ``host_key_confirm`` handler or through the application-wide one from
    ``core.hostkey_confirm`` (registered by the GUI). Without any handler —
    headless mode and tests — the key is trusted automatically, the same
    graceful fallback the main SSH stack uses.
    """
    store = hostkey_store if hostkey_store is not None else HostKeyStore(known_hosts)
    migrate_legacy_known_hosts(store.path)
    first_contact = not store.is_known(host, port)
    logger.info(
        "Подключение: host=%s port=%d user=%s timeout=%s known_hosts=%s (первый контакт: %s)",
        host,
        port,
        username,
        timeout,
        store.path,
        first_contact,
    )

    if first_contact:
        logger.info(
            "Первый контакт: узнаём ключ хоста без пароля, подтверждаем, записываем…"
        )
        try:
            server_key = await _probe_host_key(
                host=host, port=port, username=username, timeout=timeout
            )
        except (TimeoutError, OSError, asyncssh.Error) as exc:
            logger.warning("Пробное подключение не удалось: %s", exc, exc_info=True)
            raise translate_connect_error(exc) from exc
        if not await _confirm_first_key(
            server_key, host, port, host_key_confirm, confirm_first_key
        ):
            raise HostKeyMismatchError(
                f"Подключение к {host} отменено: пользователь не подтвердил "
                f"ключ хоста. Ключ в known_hosts не записан."
            )
        key = server_key.export_public_key()
        fingerprint = hashlib.sha256(key).hexdigest()[:16]
        if not store.record(host, port, key):
            raise HostKeyMismatchError(
                f"Ключ хоста {host} не сохранён в known_hosts: файл "
                "занят другим процессом. Повторите подключение."
            )
        logger.info("Ключ хоста сохранили в %s (sha256:%s…)", store.path, fingerprint)

    kwargs = build_connect_kwargs(
        host=host,
        port=port,
        username=username,
        password=password,
        key_file=key_file,
        timeout=timeout,
        known_hosts=store.path,
    )
    logger.info("Повторное подключение с проверкой ключа по %s…", store.path)
    try:
        conn = await asyncssh.connect(**kwargs)
    except (TimeoutError, OSError, asyncssh.Error) as exc:
        logger.warning("Подключение не удалось: %s", exc, exc_info=True)
        raise translate_connect_error(exc) from exc
    logger.info("SSH-соединение установлено: host=%s port=%d", host, port)
    return conn
