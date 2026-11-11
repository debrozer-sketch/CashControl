from __future__ import annotations

import contextlib
import json
import os
import platform
import threading
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from pathlib import Path

from dataclasses import dataclass, field
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pathlib import Path

from cashcontrol.infrastructure.audit_logger import get_logger
from cashcontrol.infrastructure.dc_models import from_dict, to_dict

logger = get_logger()

_IS_WINDOWS = platform.system() == "Windows"
_IS_LINUX = platform.system() == "Linux"

SSH_CLIENT_NAMES = ("kitty",)
VNC_CLIENT_NAMES = ("vncviewer_new", "vncviewer")
WINSCP_CLIENT_NAMES = ("WinSCP",)


@dataclass
class ConnectionSettings:
    ssh_login: str = "tc"
    ssh_passwords_encrypted: list[str] = field(default_factory=list)
    ssh_port: int = 22
    db_login: str = "postgres"
    db_passwords_encrypted: list[str] = field(default_factory=list)
    db_port: int = 5432
    vnc_port: int = 5900
    timeout: float = 10.0
    ping_interval: float = 5.0
    connect_timeout: float = 15.0
    # Спрашивать пользователя о доверии ключу хоста при первом подключении
    # (TOFU-диалог с fingerprint). False возвращает прежнее поведение —
    # молчаливую запись ключа. Отключать есть смысл только там, где
    # подтверждать нечем и не перед кем: автозапуск без интерфейса.
    ssh_confirm_first_key: bool = True


@dataclass
class ProgramsSettings:
    ssh_client_path: str | None = None
    vnc_client_path: str | None = None
    winscp_path: str | None = None
    db_client_path: str | None = None
    db_args_template: str = "-h {host} -p {db_port} -U {db_login}"

    def _resolve_dir(self) -> Path:
        from cashcontrol.infrastructure.path_resolver import get_soft_dir

        return get_soft_dir()

    def _default_client(self, field: str | None, names: tuple[str, ...]) -> str:
        if field and field.strip():
            return field
        # On Linux, external clients are .exe — always return empty so
        # callers fall back to built-in tools.
        if _IS_LINUX:
            return ""
        from cashcontrol.infrastructure.path_resolver import find_soft_program

        found = find_soft_program(*names, directory=self._resolve_dir())
        return str(found) if found is not None else ""

    def get_ssh_client(self) -> str:
        return self._default_client(self.ssh_client_path, SSH_CLIENT_NAMES)

    def get_vnc_client(self) -> str:
        return self._default_client(self.vnc_client_path, VNC_CLIENT_NAMES)

    def get_winscp(self) -> str:
        return self._default_client(self.winscp_path, WINSCP_CLIENT_NAMES)


@dataclass
class GeneralSettings:
    max_tabs: int = 10
    info_cache_ttl: int = 300
    # Сколько секций информации собирается одновременно. Живёт рядом с
    # info_cache_ttl, потому что оба параметра задают поведение сбора, а не
    # подключения. Границы намеренно без field(...): значения из правильно
    # написанного settings.json всегда нормальны, а неверное значение из
    # правки рукой не должно обнулять весь файл — ConfigManager._load при
    # ошибке валидации возвращает настройки по умолчанию целиком. Предел
    # проверяет InfoCollector, а поле в диалоге ограничивает ввод.
    info_parallel_workers: int = 4
    theme: str = "auto"
    history_mode: str = "session"
    setup_completed: bool = False


@dataclass
class VncPreviewSettings:
    quality: str = "Auto"
    color_level: str = "rgb222"


@dataclass
class BuiltinSettings:
    file_manager_start_dir: str = "/home/tc/storage"
    vnc_start_mode: str = "window"
    vnc_default_depth: int = 32


@dataclass
class Settings:
    connection: ConnectionSettings = field(default_factory=ConnectionSettings)
    programs: ProgramsSettings = field(default_factory=ProgramsSettings)
    general: GeneralSettings = field(default_factory=GeneralSettings)
    vnc_preview: VncPreviewSettings = field(default_factory=VncPreviewSettings)
    builtin: BuiltinSettings = field(default_factory=BuiltinSettings)


class ConfigManager:
    _instance: ConfigManager | None = None

    def __new__(cls) -> ConfigManager:
        if cls._instance is None:
            cls._instance = super().__new__(cls)
            cls._instance._initialized = False
        return cls._instance

    def __init__(self) -> None:
        if self._initialized:
            return
        self._initialized = True
        self._path = self._resolve_path()
        self._last_good_text: str | None = None
        self._settings = self._load()

    @property
    def settings(self) -> Settings:
        return self._settings

    @property
    def is_first_launch(self) -> bool:
        return not self._settings.general.setup_completed

    def reload(self) -> None:
        self._settings = self._load()

    def update(self, section: str, **fields: Any) -> None:
        """Update fields of a settings section and persist."""
        section_obj = getattr(self._settings, section)
        for key, value in fields.items():
            setattr(section_obj, key, value)
        self.save()

    @staticmethod
    def _resolve_path() -> Path:
        from cashcontrol.infrastructure.path_resolver import get_config_file
        return get_config_file()

    def _load(self) -> Settings:
        if not self._path.exists():
            return Settings()
        try:
            text = self._path.read_text(encoding="utf-8")
            data = json.loads(text)
            settings = from_dict(Settings, data)
        except Exception as e:
            return self._recover_after_corruption(e)
        self._last_good_text = text
        return settings

    def _recover_after_corruption(self, error: Exception) -> Settings:
        """Повреждённый settings.json: сохранить, попробовать резервную копию.

        Повреждённый файл не уничтожается и не перезаписывается дефолтами —
        он переименовывается в .corrupt и остаётся для диагностики (если
        rename не удался — содержимое уходит в .corrupt.<pid>). Если рядом
        есть валидный .bak — настройки восстанавливаются из него, иначе —
        безопасные значения по умолчанию. Пользователь получает уведомление
        в любом случае.
        """
        logger.warning(f"Настройки повреждены ({error}); пробую восстановление")
        try:
            corrupt_text = self._path.read_text(encoding="utf-8")
        except OSError:
            corrupt_text = None
        corrupt = self._path.with_suffix(".json.corrupt")
        try:
            self._path.replace(corrupt)
        except OSError:
            # Файл не переименовать (занят антивирусом и т.п.): содержимое
            # всё равно сохранить рядом для диагностики, а .bak не трогать.
            if corrupt_text is not None:
                alt = self._path.with_suffix(f".json.corrupt.{os.getpid()}")
                with contextlib.suppress(OSError):
                    alt.write_text(corrupt_text, encoding="utf-8")

        backup = self._path.with_suffix(".json.bak")
        if backup.exists():
            try:
                backup_text = backup.read_text(encoding="utf-8")
                data = json.loads(backup_text)
                settings = from_dict(Settings, data)
            except Exception as backup_error:
                logger.warning(
                    f"Резервная копия тоже повреждена ({backup_error}), "
                    "использую значения по умолчанию"
                )
                self._notify_recovery(False)
                return Settings()
            logger.warning("Настройки восстановлены из резервной копии")
            # Рабочий файл восстанавливается атомарно и напрямую из
            # текста копии: save() здесь нельзя — он сперва копирует
            # текущий рабочий файл (ещё повреждённый, если rename не
            # удался) в .bak и уничтожал бы единственную хорошую копию.
            try:
                self._atomic_write_text(backup_text)
                self._last_good_text = backup_text
            except OSError as write_error:
                logger.warning(
                    f"Рабочий файл настроек не восстановлен ({write_error}); "
                    ".bak остаётся нетронутым"
                )
            self._notify_recovery(True)
            return settings
        self._notify_recovery(False)
        return Settings()

    def _notify_recovery(self, restored: bool) -> None:
        message = (
            "Настройки были повреждены и восстановлены из резервной копии."
            if restored else
            "Файл настроек повреждён и не читается. Повреждённая копия "
            "сохранена рядом (*.corrupt), применены настройки по умолчанию. "
            "Зашифрованные пароли потребуется ввести заново."
        )
        logger.warning(message)
        try:
            from cashcontrol.gui import feedback
            from cashcontrol.gui.notification_manager import Level

            feedback.notify(message, Level.WARNING, title="Настройки")
        except Exception:
            # GUI ещё не поднят — уведомление покажет первый вызов
            # feedback, а пока достаточно журнала.
            pass

    def _atomic_write_text(self, text: str) -> None:
        """Атомарная запись текста в рабочий файл: tmp, fsync, replace."""
        self._path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self._path.with_name(
            f"{self._path.name}.{os.getpid()}.{threading.get_ident()}.tmp"
        )
        try:
            with open(tmp, "w", encoding="utf-8") as f:
                f.write(text)
                f.flush()
                os.fsync(f.fileno())
            tmp.replace(self._path)
        except Exception:
            with contextlib.suppress(OSError):
                tmp.unlink(missing_ok=True)
            raise

    def save(self) -> None:
        """Атомарная запись: tmp в том же каталоге, fsync, валидация, replace.

        Прямая write_text оставляла settings.json обрезанным при аварийном
        завершении процесса посреди записи — вместе с зашифрованными
        паролями. Рабочий файл не трогается, пока новый не собран и не
        провалидирован целиком. В .bak уходит последняя заведомо хорошая
        версия из памяти: копировать текущий рабочий файл нельзя — если
        он повреждён (rename в .corrupt не удался), повреждение
        перезаписало бы единственную хорошую копию.
        """
        data = json.dumps(
            to_dict(self._settings, mode="json", exclude_none=True),
            indent=2,
            ensure_ascii=False,
        )
        json.loads(data)  # валидация
        self._path.parent.mkdir(parents=True, exist_ok=True)
        if self._last_good_text is not None:
            backup = self._path.with_suffix(".json.bak")
            try:
                backup.write_text(self._last_good_text, encoding="utf-8")
            except OSError as e:
                logger.warning(f"Не удалось сохранить резервную копию настроек: {e}")
        self._atomic_write_text(data)
        self._last_good_text = data
