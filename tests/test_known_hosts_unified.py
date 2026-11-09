"""Единое хранилище known_hosts: файловый менеджер — потребитель data/known_hosts.

Регрессия: основной SSH-стек писал ключи в ``data/known_hosts``, а
файловый менеджер вёл свой стор в ``~/.config/remote-files/known_hosts``.
У одной кассы оказывалось два независимых набора доверенных ключей:
TOFU-проверка в одном стеке не видела, что другой уже доверился хосту.

Форматы строк обоих сторов совпадают (``host_expr algo base64``), поэтому
записи переносятся как есть, с дедупликацией; старый файл после переноса
переименовывается в ``known_hosts.migrated`` — это делает миграцию
идемпотентной.
"""

from __future__ import annotations

import ast
from pathlib import Path

import pytest

from cashcontrol.builtin.file_manager import known_hosts
from cashcontrol.builtin.file_manager.backends import (
    HostKeyStore,
    default_known_hosts_path,
    migrate_legacy_known_hosts,
)
from cashcontrol.core.ssh import SSHSession

# connect_with_tofu переехал в ssh_connect.py при разборе backends.py
_TOFU_SRC = Path("src/cashcontrol/builtin/file_manager/ssh_connect.py").read_text(
    encoding="utf-8"
)


@pytest.fixture
def unified_paths(tmp_path, monkeypatch):
    """data/ и legacy-каталог конфигов — во временном каталоге."""
    data_dir = tmp_path / "data"
    config_dir = tmp_path / "cfg" / "remote-files"
    from cashcontrol.infrastructure import path_resolver

    monkeypatch.setattr(path_resolver, "get_data_dir", lambda: data_dir)
    monkeypatch.setattr(known_hosts, "default_config_dir", lambda: config_dir)
    return data_dir, config_dir


def test_default_path_is_data_dir(unified_paths):
    data_dir, _ = unified_paths
    assert default_known_hosts_path() == data_dir / "known_hosts"


def test_host_key_store_defaults_to_data_dir(unified_paths):
    data_dir, _ = unified_paths
    assert HostKeyStore().path == data_dir / "known_hosts"


def test_formats_are_interchangeable(unified_paths):
    """Строка, записанная одним стеком, читается другим без конверсии."""
    data_dir, _ = unified_paths
    kh = data_dir / "known_hosts"

    store = HostKeyStore(kh)
    store.record("10.0.0.5", 22, b"ssh-ed25519 AAAAFROMSTORE")

    session = SSHSession("10.0.0.5")
    session._known_hosts_entry = lambda: (kh, "10.0.0.5")
    assert session._is_host_known() is True

    # И наоборот: строка в стиле core/ssh.py видна стору файлового менеджера.
    session2 = SSHSession("10.0.0.6")
    session2._known_hosts_entry = lambda: (kh, "10.0.0.6")
    with kh.open("a", encoding="utf-8") as f:
        f.write("10.0.0.6 ssh-ed25519 AAAAFROMCORE\n")
    assert store.is_known("10.0.0.6", 22) is True


def test_migration_moves_unique_lines(unified_paths):
    data_dir, config_dir = unified_paths
    target = data_dir / "known_hosts"
    target.parent.mkdir(parents=True, exist_ok=True)
    config_dir.mkdir(parents=True, exist_ok=True)
    target.write_text("10.0.0.1 ssh-ed25519 AAAAEXISTING\n", encoding="utf-8")
    legacy = config_dir / "known_hosts"
    legacy.write_text(
        "10.0.0.1 ssh-ed25519 AAAAEXISTING\n"
        "10.0.0.2 ssh-ed25519 AAAAONLYLEGACY\n",
        encoding="utf-8",
    )

    assert migrate_legacy_known_hosts(target) is True

    data = target.read_text(encoding="utf-8")
    assert "AAAAEXISTING" in data
    assert "AAAAONLYLEGACY" in data
    # Дубль не перенесён: доверие не должно выглядеть дважды.
    assert data.count("AAAAEXISTING") == 1
    assert not legacy.exists()
    assert (config_dir / "known_hosts.migrated").is_file()


def test_migration_is_idempotent(unified_paths):
    data_dir, config_dir = unified_paths
    target = data_dir / "known_hosts"
    config_dir.mkdir(parents=True, exist_ok=True)
    legacy = config_dir / "known_hosts"
    legacy.write_text("10.0.0.3 ssh-ed25519 AAAAMIG\n", encoding="utf-8")

    assert migrate_legacy_known_hosts(target) is True
    assert migrate_legacy_known_hosts(target) is False

    data = target.read_text(encoding="utf-8")
    assert data.count("AAAAMIG") == 1


def test_migration_skipped_when_no_legacy(unified_paths):
    _, config_dir = unified_paths
    target = Path("whatever-known-hosts")
    assert migrate_legacy_known_hosts(target) is False
    assert not (config_dir / "known_hosts.migrated").exists()


def _connect_with_tofu_source() -> str:
    tree = ast.parse(_TOFU_SRC)
    for node in ast.walk(tree):
        if isinstance(node, ast.AsyncFunctionDef) and node.name == "connect_with_tofu":
            return ast.unparse(node)
    raise AssertionError("connect_with_tofu не найден")


def test_connect_with_tofu_migrates_before_reading():
    """Миграция должна случиться до первого чтения стора, иначе единый
    файл на старте пуст и первый контакт после обновления задаст вопрос
    про уже знакомый хост."""
    src = _connect_with_tofu_source()
    assert src.index("migrate_legacy_known_hosts") < src.index("store.is_known")


def test_connect_with_tofu_confirms_before_recording():
    """Ключ пишется в стор только после подтверждения обработчиком."""
    src = _connect_with_tofu_source()
    assert src.index("_confirm_first_key") < src.index("store.record")
