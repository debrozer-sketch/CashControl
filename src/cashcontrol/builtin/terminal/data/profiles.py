"""Хранение профилей и настроек прототипа.

Portable-стиль: всё в подпапке <проект>/data/app/ рядом с кодом,
система не засоряется (%LOCALAPPDATA% не используется).
"""

from __future__ import annotations

import json
from dataclasses import asdict, dataclass
from pathlib import Path

from cashcontrol.core.security.encryption import decrypt_password, encrypt_password
from cashcontrol.infrastructure.path_resolver import get_data_dir


def _encrypt_pw(password: str | None) -> str | None:
    """Шифруем пароль перед записью на диск (Fernet/DPAPI-ключ из keystore)."""
    if not password:
        return None
    try:
        return encrypt_password(password)
    except Exception:
        return password


def _decrypt_pw(stored: str | None) -> str | None:
    """Расшифровываем пароль; legacy-значение (открытый текст) не ломаем."""
    if not stored:
        return None
    # не Fernet-токен → legacy открытый текст, без попытки расшифровки
    if not stored.startswith("gAAAA"):
        return stored
    try:
        return decrypt_password(stored)
    except Exception:
        return stored


def _app_data_dir() -> Path:
    """Папка данных: <корень проекта>/data/app (portable)."""
    # data/profiles.py -> <проект>/data/app
    app_dir = Path(__file__).resolve().parent / "app"
    app_dir.mkdir(parents=True, exist_ok=True)
    return app_dir


@dataclass
class HostProfile:
    name: str
    host: str
    username: str = "root"
    port: int = 22
    password: str | None = None
    color_tag: str = "none"  # none | red | green | blue | yellow
    last_connected: str | None = None

    @property
    def profile_id(self) -> str:
        return f"{self.host}:{self.port}:{self.username}"


@dataclass
class AppSettings:
    font_size: float = 10.0
    font_family: str | None = None
    scrollback_lines: int = 10000
    copy_on_select: bool = True
    keepalive_interval: float = 15.0
    connect_timeout: float = 15.0
    theme: str = "dark"
    # режим стрелок: "auto" (по DECCKM) | "normal" (ESC[A) | "app" (ESCOA)
    cursor_keys_mode: str = "auto"
    # тип терминала: "xterm" как PuTTY (макс. совместимость, esp. урезанные
    # terminfo на кассах), "xterm-256color" для полноценных хостов
    term_type: str = "xterm"


class _JsonStore:
    def __init__(self, filename: str) -> None:
        self._path = _app_data_dir() / filename
        self._data: dict = {}
        self._load()

    def _load(self) -> None:
        if self._path.exists():
            try:
                self._data = json.loads(self._path.read_text(encoding="utf-8"))
            except (json.JSONDecodeError, OSError):
                self._data = {}

    def _save(self) -> None:
        tmp = self._path.with_suffix(".tmp")
        tmp.write_text(json.dumps(self._data, ensure_ascii=False, indent=2), encoding="utf-8")
        tmp.replace(self._path)

    # dict-like
    def get(self, key: str, default: object = None) -> object:
        return self._data.get(key, default)

    def set(self, key: str, value: object) -> None:
        self._data[key] = value
        self._save()


class ProfileStore:
    """Профили хостов + настройки + последние подключения."""

    def __init__(self) -> None:
        self._store = _JsonStore("profiles.json")
        self.settings = AppSettings()
        self._load_settings()

    # ---- settings ----

    def _load_settings(self) -> None:
        raw = self._store.get("settings", {})
        for f in self.settings.__dataclass_fields__:
            if f in raw:
                setattr(self.settings, f, raw[f])

    def save_settings(self) -> None:
        self._store.set("settings", asdict(self.settings))

    # ---- profiles ----

    @property
    def _profiles(self) -> list[dict]:
        return self._store.get("profiles", [])

    def all_profiles(self) -> list[HostProfile]:
        # фильтруем неизвестные ключи (миграция старых форматов)
        valid = set(HostProfile.__dataclass_fields__)
        profiles = []
        for p in self._profiles:
            entry = {k: v for k, v in p.items() if k in valid}
            if entry.get("password"):
                entry["password"] = _decrypt_pw(entry["password"])
            profiles.append(entry)
        return [HostProfile(**entry) for entry in profiles]

    def upsert(self, profile: HostProfile) -> None:
        profiles = [dict(p) for p in self._profiles]
        # пароль храним только в шифрованном виде
        entry_pw = _encrypt_pw(profile.password)
        for i, p in enumerate(profiles):
            if p.get("profile_id") == profile.profile_id or (
                p.get("host") == profile.host and p.get("port") == profile.port
                and p.get("username") == profile.username
            ):
                profiles[i] = asdict(profile)
                profiles[i]["profile_id"] = profile.profile_id
                profiles[i]["password"] = entry_pw
                break
        else:
            entry = asdict(profile)
            entry["profile_id"] = profile.profile_id
            entry["password"] = entry_pw
            profiles.append(entry)
        self._store.set("profiles", profiles)

    def delete(self, profile: HostProfile) -> None:
        profiles = [p for p in self._profiles
                    if not (p["host"] == profile.host and p["port"] == profile.port
                            and p["username"] == profile.username)]
        self._store.set("profiles", profiles)

    # ---- recent ----

    def push_recent(self, profile: HostProfile) -> None:
        recents: list = self._store.get("recent", [])
        recents = [p for p in recents if p != profile.profile_id]
        recents.insert(0, profile.profile_id)
        self._store.set("recent", recents[:10])

    def recent_ids(self) -> list[str]:
        return list(self._store.get("recent", []))

    # ---- known hosts (TOFU) ----

    @property
    def known_hosts_path(self) -> Path:
        """Общий known_hosts основного приложения (data/known_hosts).

        Свой стор терминала расщеплял доверие к одной кассе: ключ,
        подтверждённый в основном окне, терминал не знал, и наоборот.
        Старый файл переносится в общий один раз и переименовывается.
        """
        shared = get_data_dir() / "known_hosts"
        legacy = _app_data_dir() / "known_hosts"
        if legacy.exists():
            self._migrate_legacy(legacy, shared)
        return shared

    @staticmethod
    def _migrate_legacy(legacy: Path, shared: Path) -> None:
        try:
            shared.parent.mkdir(parents=True, exist_ok=True)
            existing = set(
                shared.read_text(encoding="utf-8").splitlines()
            ) if shared.exists() else set()
            lines = [
                ln for ln in legacy.read_text(encoding="utf-8").splitlines()
                if ln.strip()
            ]
            add = [ln for ln in lines if ln not in existing]
            if add:
                with shared.open("a", encoding="utf-8") as f:
                    f.write("\n".join(add) + "\n")
            legacy.rename(legacy.with_name("known_hosts.migrated"))
        except OSError as exc:
            # перенос — оптимизация, а не условие работы: при недоступном
            # файле терминал продолжит писать в общий known_hosts
            import logging

            logging.getLogger(__name__).warning(
                "known_hosts migration skipped: %s", exc
            )
