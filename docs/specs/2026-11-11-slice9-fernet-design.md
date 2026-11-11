# Кусок 9: fernet в cc-crypto (снятие cryptography)

Дата: 2026-11-11
Супер-документ: docs/specs/2026-11-09-hybrid-rust-port-design.md
Предыдущий: docs/specs/2026-11-11-slice8-kernel-scp-design.md (влит)

## Зачем

cryptography (9.8 МБ с _cffi_backend.pyd) осталась в dist из-за одного
потребителя — Fernet: пароли в settings.json, ключ мастера в .keystore,
пароли профилей терминала. Fernet — это AES-128-CBC + HMAC-SHA256 на
32-байтном ключе (sign || enc): чистые Rust-крейты дают паритет без
системных зависимостей. После куска 9 в lib остаются только
PySide6+shiboken+qfluentwidgets и мелочь — питон = фасад.

## Контракт Fernet (что обязано совпасть байт-в-байт)

- Ключ: 32 байта, urlsafe-base64 без паддинга; key[..16] — HMAC-SHA256
  (подпись), key[16..] — AES-128 ключ.
- Токен: `0x80 || ts(u64 be) || IV(16) || AES-CBC(PKCS7)(plaintext)
  || HMAC-SHA256(всё вышестоящее)`, всё urlsafe-base64 без паддинга.
  С токена начинается `gAAAAA` (0x80 + свежий ts) — profiles.py
  различает legacy-plaintext по этому префиксу.
- decrypt без TTL принимает любой ts (python-сторона ttl не передаёт).
- Байт-в-байт совместимость в обе стороны с cryptography.fernet из venv.

## Задачи

1. **cc-crypto::fernet** — generate_key/encrypt/decrypt (aes, cbc,
   hmac, sha2, base64, subtle). Rust-тесты: roundtrip, вектор от
   venv-cryptography (захардкожен), битый HMAC/ключ/версия, края
   паддинга (пустой ввод, ввод кратный 16).
2. **Мост** — pyfunctions `fernet_generate_key`, `fernet_encrypt(key,
   plaintext)`, `fernet_decrypt(key, token)`; ошибка — RuntimeError с
   тегом `invalid_token`. pytest: взаимная совместимость с
   cryptography из venv в обе стороны.
3. **Python** — encryption.py: Fernet/InvalidToken → kernel-вызовы
   (ключ хранится как urlsafe-b64 строка); profiles.py без изменений
   (ходит через encryption). Ошибки расшифровки — тег-исключение
   InvalidTokenError вместо cryptography.InvalidToken.
4. **Сборка и живая проверка** — build_dist: `cryptography`,
   `_cffi_backend` в SKIP_PKGS (−9.8 МБ); dist-питон расшифровывает
   СУЩЕСТВУЮЩИЕ блобы настроек (профиль данных пользователя) — вот
   доказательство байт-паритета на живых данных. AGENTS.md, merge.

## Не-цели

- TTL-проверки токена (не используются), key rotation, HKDF.
- keyring-путь Linux: остаётся питоновским (Windows-only продукт).
- DPAPI: уже в ядре (crypto::dpapi), не трогаем.
