"""
Encryption module — secure password storage using Fernet symmetric encryption.

Passwords are stored encrypted in settings.json. Master key is stored in
data/.keystore: on Windows the Fernet key is sealed with DPAPI
(crypt32 через ctypes, см. core/security/dpapi.py); on Linux it is stored
in the OS keyring (keyring/libsecret) with a fallback to a plaintext file
(chmod 0600). A legacy plaintext base64 key found there is migrated on
first load. On first use, master key is generated.
"""

from __future__ import annotations

import os
import platform
from typing import TYPE_CHECKING

from cryptography.fernet import Fernet, InvalidToken

from cashcontrol.core.security.dpapi import (
    dpapi_available,
    dpapi_protect,
    dpapi_unprotect,
)
from cashcontrol.infrastructure.audit_logger import get_logger
from cashcontrol.infrastructure.path_resolver import get_keystore_file

if TYPE_CHECKING:
    from pathlib import Path

logger = get_logger()

_KEYRING_SERVICE = "cashcontrol"
_KEYRING_KEY = "master_key"


def _keyring_available() -> bool:
    """Check if the keyring module is available for Linux."""
    try:
        import keyring  # noqa: F401
        return True
    except ImportError:
        return False


def _keyring_get() -> bytes | None:
    """Retrieve master key from OS keyring (Linux: libsecret/KWallet)."""
    if not _keyring_available():
        return None
    try:
        import keyring
        return keyring.get_password(_KEYRING_SERVICE, _KEYRING_KEY)
    except Exception:
        return None


def _keyring_set(data: bytes) -> bool:
    """Store master key in OS keyring (Linux: libsecret/KWallet).

    Возвращает True только после проверенного чтения назад: backend может
    быть установлен, но неработоспособен (нет Secret Service и т.п.) —
    тогда вызывающий код обязан оставить файловую копию ключа, иначе
    ключ теряется вместе с .keystore.
    """
    if not _keyring_available():
        return False
    try:
        import keyring
        keyring.set_password(_KEYRING_SERVICE, _KEYRING_KEY, data.decode("utf-8"))
        stored = keyring.get_password(_KEYRING_SERVICE, _KEYRING_KEY)
    except Exception as e:
        logger.warning(f"Failed to store key in keyring: {e}")
        return False
    if not isinstance(stored, str) or stored.encode("utf-8") != data:
        logger.warning("Keyring did not return the stored key back")
        return False
    return True


def _secure_store_key(key: bytes, path: Path) -> None:
    """Write key to file with secure permissions."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = path.with_suffix(".tmp")
    tmp_path.write_bytes(key)
    os.chmod(str(tmp_path), 0o600)
    # replace, а не rename: на Windows rename поверх существующего файла
    # бросает FileExistsError, а перезаписать старую копию ключа — ровно
    # то, что здесь нужно (миграция legacy-ключа поверх plaintext).
    tmp_path.replace(path)


class EncryptionManager:
    """
    Manages encryption/decryption of sensitive data using Fernet.

    Singleton pattern — one master key per application instance.
    Master key is stored in data/.keystore file, optionally protected
    by OS keyring (Linux) or DPAPI (Windows).
    """

    _instance: EncryptionManager | None = None
    _fernet: Fernet | None = None
    _keystore_path: Path

    def __new__(cls) -> EncryptionManager:
        if cls._instance is None:
            cls._instance = super().__new__(cls)
            cls._instance._initialized = False
        return cls._instance

    def __init__(self) -> None:
        if self._initialized:
            return
        self._initialized = True
        self._keystore_path = get_keystore_file()
        self._key_is_open = False
        self._fernet = self._load_or_create_key()

    def _load_or_create_key(self) -> Fernet:
        """
        Load master key from keystore or create new one.

        Loading order:
        1. DPAPI-sealed blob (Windows)
        2. OS keyring (Linux/macOS with keyring installed)
        3. Plaintext base64 Fernet key (legacy, migrated to OS keyring)

        A corrupted existing keystore raises loudly instead of silently
        regenerating (which would make all stored passwords undecryptable).

        Returns:
            Fernet instance with master key

        Raises:
            RuntimeError: If an existing keystore cannot be decrypted
        """
        if self._keystore_path.exists():
            return Fernet(self._load_key_bytes())

        # Файла нет, но ключ мог остаться только в keyring: после
        # проверенной записи файловая копия удаляется. Без этого чтения
        # каждый перезапуск генерировал бы новый ключ и делал все
        # сохранённые пароли нечитаемыми.
        stored = _keyring_get()
        if stored is not None:
            kr_bytes = (
                stored.encode("utf-8") if isinstance(stored, str) else stored
            )
            try:
                fernet = Fernet(kr_bytes)
            except Exception as e:
                raise RuntimeError(self._corrupt_message()) from e
            logger.debug("Master key loaded from OS keyring (keystore absent)")
            return fernet

        key = Fernet.generate_key()
        self._write_key_bytes(key)
        logger.info("New master key generated and stored")
        return Fernet(key)

    def _load_key_bytes(self) -> bytes:
        raw = self._keystore_path.read_bytes()

        # Try DPAPI (Windows)
        if dpapi_available():
            key = dpapi_unprotect(raw)
            if key is not None:
                try:
                    Fernet(key)
                except Exception as e:
                    raise RuntimeError(self._corrupt_message()) from e
                logger.debug("Master key loaded from DPAPI-protected keystore")
                return key

        # Try keyring (Linux/macOS)
        keyring_str = _keyring_get()
        if keyring_str is not None:
            keyring_bytes = keyring_str.encode("utf-8") if isinstance(
                keyring_str, str) else keyring_str
            try:
                Fernet(keyring_bytes)
            except Exception as e:
                raise RuntimeError(self._corrupt_message()) from e
            logger.debug("Master key loaded from OS keyring")
            return keyring_bytes

        # Legacy plaintext base64 key
        try:
            Fernet(raw)
        except Exception as e:
            raise RuntimeError(self._corrupt_message()) from e

        # Migrate to OS keyring or secure file
        if dpapi_available():
            logger.info("Migrating legacy plaintext keystore to DPAPI")
            self._write_key_bytes(raw)
        elif _keyring_available():
            logger.info("Migrating legacy plaintext keystore to OS keyring")
            if _keyring_set(raw):
                # Файл удаляем только после проверенной записи в keyring:
                # при сбое backend'а остаётся прежняя рабочая копия.
                self._keystore_path.unlink(missing_ok=True)
                self._key_is_open = False
            else:
                logger.warning(
                    "OS keyring write failed, master key kept in secure "
                    "file (chmod 0600)"
                )
                _secure_store_key(raw, self._keystore_path)
                self._key_is_open = True
        else:
            logger.warning(
                "No OS keyring available, master key kept in secure file (chmod 0600)"
            )
            _secure_store_key(raw, self._keystore_path)
            self._key_is_open = True
        return raw

    def _write_key_bytes(self, key: bytes) -> None:
        if dpapi_available():
            blob = dpapi_protect(key)
            # Проверяем распаковку до записи: защищённый блоб бесполезен,
            # если его нельзя вернуть обратно (сбой CryptUnprotectData).
            if dpapi_unprotect(blob) != key:
                logger.warning(
                    "DPAPI round-trip failed, master key kept in secure "
                    "file (chmod 0600)"
                )
                _secure_store_key(key, self._keystore_path)
                self._key_is_open = True
                return
            self._keystore_path.write_bytes(blob)
            self._set_keystore_hidden(True)
            self._key_is_open = False
        elif _keyring_available():
            if _keyring_set(key):
                # Файл удаляем только после проверенной записи в keyring:
                # при сбое backend'а остаётся файловая копия ключа.
                self._keystore_path.unlink(missing_ok=True)
                self._key_is_open = False
            else:
                logger.warning(
                    "OS keyring write failed, master key kept in secure "
                    "file (chmod 0600)"
                )
                _secure_store_key(key, self._keystore_path)
                self._key_is_open = True
        else:
            _secure_store_key(key, self._keystore_path)
            self._key_is_open = True

    @property
    def key_is_open(self) -> bool:
        """Ключ лежит в data/.keystore открытым текстом.

        Случай, когда недоступны и DPAPI, и OS keyring: расшифровать пароли
        может любой, кто читает файлы пользователя. Фолбэк осознанный, но
        пользователь должен о нём знать.
        """
        return self._key_is_open

    def _set_keystore_hidden(self, hidden: bool) -> None:
        try:
            if platform.system() == "Windows":
                import ctypes
                attribute = 0x02 if hidden else 0x80  # HIDDEN / NORMAL
                ctypes.windll.kernel32.SetFileAttributesW(
                    str(self._keystore_path), attribute
                )
        except Exception as e:
            logger.debug(f"Could not update keystore file attributes: {e}")

    @staticmethod
    def _corrupt_message() -> str:
        return (
            "Файл data/.keystore повреждён или не расшифровывается. "
            "Сохранённые пароли станут нечитаемы при замене ключа. "
            "Если это ожидаемо — удалите .keystore и заново введите пароли; "
            "иначе восстановите файл из резервной копии."
        )

    def encrypt(self, plaintext: str) -> str:
        """Encrypt string to base64-encoded ciphertext."""
        if not plaintext:
            return ""
        try:
            encrypted_bytes = self._fernet.encrypt(plaintext.encode("utf-8"))
            return encrypted_bytes.decode("ascii")
        except Exception as e:
            logger.error(f"Encryption failed: {e}")
            raise

    def decrypt(self, ciphertext: str) -> str:
        """Decrypt base64-encoded ciphertext to plaintext."""
        if not ciphertext:
            return ""
        try:
            decrypted_bytes = self._fernet.decrypt(ciphertext.encode("ascii"))
            return decrypted_bytes.decode("utf-8")
        except InvalidToken:
            logger.error("Decryption failed: invalid token or wrong key")
            raise
        except Exception as e:
            logger.error(f"Decryption failed: {e}")
            raise

    def encrypt_list(self, plaintexts: list[str]) -> list[str]:
        """Encrypt list of strings."""
        return [self.encrypt(text) for text in plaintexts if text]

    def decrypt_list(self, ciphertexts: list[str]) -> list[str]:
        """Decrypt list of encrypted strings (skips invalid tokens)."""
        decrypted = []
        for cipher in ciphertexts:
            if not cipher:
                continue
            try:
                decrypted.append(self.decrypt(cipher))
            except InvalidToken:
                logger.warning("Skipping invalid encrypted token")
                continue
        return decrypted

    @classmethod
    def _reset_singleton(cls) -> None:
        """Reset singleton (for testing only)."""
        cls._instance = None


# ── Convenience functions ─────────────────────────────


def encrypt_password(password: str) -> str:
    """Encrypt password (convenience function)."""
    manager = EncryptionManager()
    return manager.encrypt(password)


def decrypt_password(encrypted: str) -> str:
    """Decrypt password (convenience function)."""
    manager = EncryptionManager()
    return manager.decrypt(encrypted)


def encrypt_passwords(passwords: list[str]) -> list[str]:
    """Encrypt list of passwords."""
    manager = EncryptionManager()
    return manager.encrypt_list(passwords)


def decrypt_passwords(encrypted_list: list[str]) -> list[str]:
    """Decrypt list of passwords."""
    manager = EncryptionManager()
    return manager.decrypt_list(encrypted_list)
