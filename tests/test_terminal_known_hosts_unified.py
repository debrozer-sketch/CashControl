"""known_hosts вендоренного терминала живёт в общем data/known_hosts.

Раньше терминал вёл свой стор в builtin/terminal/data/app/known_hosts:
доверие к одной кассе расщеплялось между основным стеком и терминалом,
и TOFU-подтверждение из основного окна на терминал не действовало.
Путь переопределяется на общий data/known_hosts, старый файл переносится
(дедупликация по строке, прежний переименовывается — идемпотентно).
"""

from __future__ import annotations

import sys

import pytest

from cashcontrol.builtin.ssh_terminal_launcher import builtin_terminal_root

pytestmark = pytest.mark.skipif(
    not builtin_terminal_root().is_dir(),
    reason="vendored builtin/terminal is not present",
)


@pytest.fixture
def profiles_module(tmp_path, monkeypatch):
    from cashcontrol.infrastructure import path_resolver

    monkeypatch.setattr(
        path_resolver, "get_data_dir", lambda: tmp_path / "data", raising=False
    )
    root = builtin_terminal_root()
    if str(root) not in sys.path:
        sys.path.insert(0, str(root))
    import data.profiles as profiles

    # модуль мог быть импортирован ранее: привязка get_data_dir внутри
    # profiles.py уже состоялась, подменяем и её
    monkeypatch.setattr(
        profiles, "get_data_dir", lambda: tmp_path / "data", raising=False
    )
    # путь legacy-стора тоже подменяем во временный каталог
    monkeypatch.setattr(
        profiles, "_app_data_dir", lambda: tmp_path / "terminal-app", raising=False
    )
    return profiles, tmp_path


def test_shared_path_is_data_known_hosts(profiles_module):
    profiles, tmp_path = profiles_module
    store = profiles.ProfileStore()
    assert store.known_hosts_path == tmp_path / "data" / "known_hosts"


def test_legacy_file_is_migrated_and_renamed(profiles_module):
    profiles, tmp_path = profiles_module
    legacy_dir = tmp_path / "terminal-app"
    legacy_dir.mkdir(parents=True, exist_ok=True)
    legacy = legacy_dir / "known_hosts"
    entry = "[10.0.0.9]:22 ssh-ed25519 AAAAOLDTERMINAL"
    legacy.write_text(entry + "\n", encoding="utf-8")

    store = profiles.ProfileStore()
    shared = store.known_hosts_path

    assert shared.exists()
    assert entry in shared.read_text(encoding="utf-8")
    assert not legacy.exists()
    assert (legacy_dir / "known_hosts.migrated").exists()


def test_migration_deduplicates_and_is_idempotent(profiles_module):
    profiles, tmp_path = profiles_module
    legacy_dir = tmp_path / "terminal-app"
    legacy_dir.mkdir(parents=True, exist_ok=True)
    entry = "[10.0.0.7]:22 ssh-ed25519 AAAADUP"
    (legacy_dir / "known_hosts").write_text(
        entry + "\n[10.0.0.8]:22 ssh-ed25519 AAAAOTHER\n", encoding="utf-8"
    )

    store = profiles.ProfileStore()
    shared = store.known_hosts_path
    shared.write_text(entry + "\n", encoding="utf-8")  # уже есть в общем

    assert store.known_hosts_path == shared  # повторный доступ — миграция уже сделана
    data = shared.read_text(encoding="utf-8")
    assert data.count("AAAADUP") == 1
    assert "AAAAOTHER" not in data  # legacy переименован, второй раз не переносится
