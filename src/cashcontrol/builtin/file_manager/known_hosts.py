"""Хранилище ключей хостов: единый known_hosts и миграция старого стора."""

from __future__ import annotations

import logging
import os
from pathlib import Path

logger = logging.getLogger("cashcontrol.builtin.file_manager.known_hosts")


def default_config_dir() -> Path:
    """Global config directory (overridable via ``RFILES_CONFIG_DIR``)."""
    config_dir = os.environ.get("RFILES_CONFIG_DIR")
    if config_dir:
        return Path(config_dir).expanduser()
    return Path.home() / ".config" / "remote-files"


def host_expr(host: str, port: int) -> str:
    """known_hosts host expression (bracketed when a non-default port is used)."""
    if port == 22:
        return host
    return f"[{host}]:{port}"


class HostKeyStore:
    """TOFU host key store; matches OpenSSH ``known_hosts`` line format.

    Lines are ``<host_expr> <key_type> <base64>`` so the file stays human
    readable and interchangeable with OpenSSH tooling where possible.
    """

    def __init__(self, path: Path | None = None) -> None:
        # Единое хранилище приложения: раньше здесь лежал отдельный файл в
        # ~/.config/remote-files, и у одной кассы оказывалось два независимых
        # набора доверенных ключей — контроль расщеплялся.
        self.path = Path(path) if path is not None else default_known_hosts_path()

    def host_expr(self, host: str, port: int) -> str:
        return host_expr(host, port)

    def is_known(self, host: str, port: int) -> bool:
        """Return True when the host expression already has at least one key."""
        expr = self.host_expr(host, port)
        if not self.path.is_file():
            return False
        for line in self.path.read_text(encoding="utf-8").splitlines():
            parts = line.split()
            if parts and parts[0] == expr:
                return True
        return False

    def record(self, host: str, port: int, exported_public_key: bytes) -> bool:
        """Append a public key for the given host (mismatched keys are not replaced).

        Запись идёт под теми же блокировками, что и основной SSH-стек:
        без них append попадал в inode исходного файла, который core-стек
        заменял атомарным tmp.replace — запись терялась при «успешном»
        результате. Возвращает True, если строка подтверждённо в файле.
        """
        from cashcontrol.core.ssh import _KH_THREAD_LOCK, _known_hosts_file_lock

        self.path.parent.mkdir(parents=True, exist_ok=True)
        expr = self.host_expr(host, port)
        text = exported_public_key.decode("ascii")
        line = f"{expr} {text}\n"
        with _KH_THREAD_LOCK, _known_hosts_file_lock(self.path) as locked:
            if not locked:
                # Чужой процесс держит known_hosts: писать нельзя —
                # наша строка оказалась бы в снапшоте, который он
                # заменит. Вызывающий обязан отказаться от доверия.
                return False
            with self.path.open("a", encoding="utf-8") as handle:
                handle.write(line)
                return True

    def __repr__(self) -> str:  # pragma: no cover - debug aid
        return f"HostKeyStore({str(self.path)!r})"


def default_known_hosts_path() -> Path:
    """Единое для приложения хранилище ключей: data/known_hosts.

    Основной SSH-стек (``core/ssh.py``) пишет и проверяет ключи здесь, и
    файловый менеджер становится потребителем того же файла: один хост —
    один набор доверенных ключей. Отдельный путь в ``~/.config/remote-files``
    остался только у конфигов rfiles CLI (``default_config_dir``), записи
    из старого known_hosts оттуда переносит ``migrate_legacy_known_hosts``.
    """
    from cashcontrol.infrastructure.path_resolver import get_data_dir

    return get_data_dir() / "known_hosts"


def migrate_legacy_known_hosts(target: Path) -> bool:
    """Перенести записи из старого стора (~/.config/remote-files) в единый.

    Форматы строк обоих сторов совпадают (``host_expr algo base64``), поэтому
    записи переносятся как есть, с дедупликацией по полной строке. Старый
    файл переименовывается в ``known_hosts.migrated`` — это одновременно
    признак выполненной миграции, поэтому повторный вызов ничего не делает.
    Возвращает True, если перенос состоялся.
    """
    legacy = default_config_dir() / "known_hosts"
    if legacy == target or not legacy.is_file():
        return False
    migrated = legacy.with_suffix(".migrated")
    if migrated.is_file():
        return False

    existing: set[str] = set()
    if target.is_file():
        existing = {
            line for line in target.read_text(encoding="utf-8").splitlines() if line.strip()
        }
    incoming = [
        line
        for line in legacy.read_text(encoding="utf-8").splitlines()
        if line.strip() and line not in existing
    ]
    if incoming:
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open("a", encoding="utf-8") as handle:
            handle.write("\n".join(incoming) + "\n")
    try:
        legacy.rename(migrated)
    except OSError as exc:
        # Два процесса могли мигрировать одновременно: у Windows rename
        # поверх существующего файла — ошибка. Записи уже перенесены,
        # это не сбой подключения.
        logger.warning("Не удалось переименовать %s: %s", legacy, exc)
        return False
    logger.info(
        "known_hosts мигрирован: %s -> %s (%d новых записей)", legacy, target, len(incoming)
    )
    return True
