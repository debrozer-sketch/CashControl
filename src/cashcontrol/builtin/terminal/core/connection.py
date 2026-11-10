"""SSH-соединение терминала: ядро cashcore (russh), TOFU через врата ядра.

Срез 3б: asyncssh-клиент заменён kernel SshSession (cashcore-мост).
TOFU живёт в ядре (known_hosts общий с основным приложением, формат
host_expression: голый host для порта 22); решение пользователя
доставляется run_coroutine_threadsafe на qasync-цикл child'а —
connect идёт в worker-потоке (block_on ядра), как в main app.
"""

from __future__ import annotations

import asyncio
import logging
from pathlib import Path
from typing import Optional

from cashcontrol.core import hostkey_confirm
from cashcontrol.core.native import cashcore
from cashcontrol.infrastructure.audit_logger import audit_log

_LOG = logging.getLogger("ssh_term.core.connection")

# Потолок ожидания решения TOFU из диалога (паритет main app).
_HOSTKEY_DIALOG_TIMEOUT = 600.0


def _make_bridge(
    host: str,
    port: int,
    username: str,
    known_hosts_path: str,
    connect_timeout: float,
    keepalive_interval: float,
):
    """Фабрика моста — точка подмены в тестах (FakeBridge)."""
    return cashcore.SshSession(
        host,
        known_hosts_path,
        port=port,
        username=username,
        connect_timeout_s=connect_timeout,
        keepalive_s=keepalive_interval,
    )


class SSHConnection:
    """Одно SSH-соединение к хосту (ядро russh). Без Qt."""

    def __init__(
        self,
        host: str,
        username: str,
        port: int = 22,
        password: Optional[str] = None,
        client_keys: Optional[list[str]] = None,
        known_hosts_path: Optional[Path] = None,
        connect_timeout: float = 15.0,
        keepalive_interval: float = 15.0,
    ) -> None:
        self.host = host
        self.port = port
        self.username = username
        self._password = password
        self._known_hosts_path = known_hosts_path
        self._connect_timeout = connect_timeout
        self._keepalive_interval = keepalive_interval

        self._bridge = _make_bridge(
            host,
            port,
            username,
            str(known_hosts_path or ""),
            connect_timeout,
            keepalive_interval,
        )
        self._loop: Optional[asyncio.AbstractEventLoop] = None
        self._closed = False

        # заполняется после успешного коннекта
        self.successful_password: Optional[str] = None
        # врата отвергли decision="changed" (для текста ошибки host_key_mismatch)
        self._hostkey_changed = False

    # ---- properties ----

    @property
    def is_connected(self) -> bool:
        return not self._closed and self._bridge.is_connected()

    # ---- public API ----

    async def connect(self) -> None:
        """Подключение (или реконнект). Бросает исключение при неудаче.

        connect — в worker-потоке (asyncio.to_thread): block_on ядра
        из главного потока qasync против диалога TOFU = дедлок.
        """
        if self._closed:
            raise RuntimeError("connection closed for good")
        if self.is_connected:
            return
        self._loop = asyncio.get_running_loop()
        self._bridge.set_hostkey_handler(self._hostkey_gate)

        # Пароль профиля из stdin — единственная попытка (паритет
        # прежнего терминала); без пароля — пустой список (ядро
        # вернёт auth_failed, не traceback).
        passwords = [self._password] if self._password else []
        try:
            password = await asyncio.to_thread(self._bridge.connect, passwords)
        except RuntimeError as exc:
            text = str(exc)
            if text.startswith("host_key_mismatch:"):
                # ядро не различает «ключ изменился» и «врата отклонили
                # первое подключение»: причина берётся из нашего врата
                if self._hostkey_changed:
                    raise ConnectionError(
                        f"Ключ хоста {self.host} изменился — подключение "
                        "отклонено. Удалите строку хоста в data/known_hosts, "
                        "если смена ключа ожидаема."
                    ) from exc
                raise ConnectionError(
                    f"Подключение к {self.host} отменено: ключ хоста не принят."
                ) from exc
            if text.startswith("connect_timeout:"):
                raise TimeoutError(f"Таймаут подключения к {self.host}") from exc
            if text.startswith("auth_failed:"):
                raise PermissionError(f"Аутентификация не прошла: {exc}") from exc
            raise ConnectionError(f"Не удалось подключиться к {self.host}: {exc}") from exc

        self.successful_password = password or None

    async def close(self) -> None:
        """Закрыть навсегда (реконнект запрещён)."""
        self._closed = True
        if self._bridge.is_connected():
            try:
                await asyncio.wait_for(
                    asyncio.to_thread(self._bridge.disconnect), timeout=5.0
                )
            except (asyncio.TimeoutError, OSError):
                pass

    def open_pty(self, cols: int, rows: int, term_type: str):
        """Открыть PTY-канал ядра (block_on в worker-потоке моста)."""
        if self._closed:
            raise RuntimeError("connection closed for good")
        return self._bridge.open_pty(cols=cols, rows=rows, term=term_type)

    # ---- internals ----

    def _hostkey_gate(
        self,
        decision: str,
        expected: Optional[str],
        algorithm: str,
        bits: int,
        fingerprint: str,
    ) -> tuple[bool, bool]:
        """Врата TOFU: вызывает ядро из handshake (worker-поток).

        Решение доставляется run_coroutine_threadsafe на qasync-цикл
        child'а: handler регистрирует main.py терминала (без него —
        headless-фолбэк «доверять первому контакту»).
        """
        info = hostkey_confirm.HostKeyInfo(
            host=self.host, port=self.port,
            algorithm=algorithm, bits=bits, fingerprint=fingerprint,
        )
        if decision == "changed":
            self._hostkey_changed = True
            _LOG.warning(
                "TOFU: ключ хоста %s изменился (%s %s, был %s) — отклонено",
                self.host, algorithm, fingerprint, expected,
            )
            return False, False

        handler = hostkey_confirm.get_handler()
        if handler is None or self._loop is None or self._loop.is_closed():
            _LOG.info("TOFU: диалог недоступен, ключ доверен: %s", fingerprint)
            return True, False

        async def _ask() -> bool:
            return bool(await handler(info))

        future = asyncio.run_coroutine_threadsafe(_ask(), self._loop)
        try:
            trusted = bool(future.result(timeout=_HOSTKEY_DIALOG_TIMEOUT))
        except Exception:  # noqa: BLE001 - отказ безопаснее автодоверия
            _LOG.exception("TOFU dialog failed [host=%s]", self.host)
            trusted = False
        audit_log(
            action_type="connection",
            action_name="host_key_confirm",
            target=self.host,
            result="trusted" if trusted else "rejected",
            detail=f"{algorithm} {fingerprint}",
        )
        return trusted, False
