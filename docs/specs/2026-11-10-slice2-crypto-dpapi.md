# Кусок 2: крипта — DPAPI-пара в ядре

Дата: 2026-11-10
Спека: docs/specs/2026-11-09-hybrid-rust-port-design.md («Порядок
портирования», шаг 2).

## Замысел

Пара функций DPAPI (CryptProtectData/CryptUnprotectData) — первый
нечовый кусок порта: маленький, изолированный, с точным эталоном
поведения (`core/security/dpapi.py` в _3). Готовит почву SSH-кусу:
хранение паролей касс опирается на keystore, keystore — на DPAPI.

## Границы

- **В ядро уходит:** только DPAPI-пара (`dpapi.py` из _3, 106 строк):
  seal/unseal над crypt32, описание «CashControl», энтропия по
  умолчанию `b"CashControl.keystore.v1"`.
- **Остаётся в Python:** Fernet-шифрование, EncryptionManager,
  keystore-файл, keyring (Linux), миграции legacy-ключа. Это логика
  профиля, а не протокола — кандидаты на более поздние куски.
- **Паритет форматов:** DPAPI-блоб стандартный; запечатанное _3
  (ctypes/win32crypt) расшифровывается ядром и наоборот. Общий профиль
  данных v3/v4 продолжает работать без миграции.

## Контракт моста

```
cashcore.dpapi_protect(data: bytes, entropy: bytes = None) -> bytes
    # raises RuntimeError при отказе crypt32 (паритет: OSError в _3)
cashcore.dpapi_unprotect(blob: bytes, entropy: bytes = None) -> bytes | None
    # None при неверной энтропии / чужих данных / сбое (паритет _3)
```

- Описание блоба всегда «CashControl» (константа ядра, не параметр).
- `entropy=None` → дефолт `b"CashControl.keystore.v1"`.
- GIL: криптовызовы блокирующие (микросекунды) — под `allow_threads`
  для единообразия.
- Возврат bytes: `PyBytes` из выделенного буфера, LocalFree после
  копирования.

## Крейт cc-crypto

`native/core/crypto` в workspace. Публичный API:

```rust
pub fn dpapi_protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>, CryptoError>;
pub fn dpapi_unprotect(blob: &[u8], entropy: &[u8]) -> Option<Vec<u8>>;
```

- Вызовы crypt32 через **windows-sys** (прямая зависимость крейта, фичи:
  `Win32_Security_Cryptography`, `Win32_System_Memory` для LocalFree,
  `Win32_Foundation`).
- `CRYPT_INTEGER_BLOB` берётся готовый из windows-sys, не ручная
  структура. Restype `BOOL`, ошибка через `GetLastError`.
- `dwFlags = 0` — как в _3 (не CRYPTPROTECT_UI_FORBIDDEN: формат блоба
  тот же, но отход от эталона без причины не делаем).
- `szDataDescr` — PCWSTR: UTF-16 `"CashControl"` с завершающим нулём.
- `ppszDataDescr` на выходе — `null_mut()` (в _3 byref без освобождения
  — скрытая утечка, не копируем; описание не проверяется).
- `CryptoError` — thiserror; код ошибки LastError в тексте.
- Rust-тесты: round-trip, неверная энтропия → None, мусорный блоб →
  None. Тесты только под windows (`#[cfg(windows)]`).
- Крейт добавляется в `[workspace] members` (`native/Cargo.toml`).

## Обновление Python-фасада

`src/cashcontrol/core/security/dpapi.py` в v4 становится делегацией:
сигнатуры функций прежние (dpapi_available/protect/unprotect),
реализация — вызов `cashcore` (ленивый импорт внутри функций — так
стабится в тестах). Константа `_DPAPI_ENTROPY` сохраняется (её
используют тесты). `dpapi_available` = Windows **и** мост импортируется;
при отсутствии pyd — False: контракт «callers решают, оставлять ли
ключ открытым» выполняется без ImportError. Фолбэка на ctypes не
оставляем: ядро собирается тем же процессом сборки, что и дистрибутив.

## Анти-пример

Портить EncryptionManager целиком (Fernet на Rust): тащит в ядро
формат профиля и ключи, а выигрыша для SSH-куса не даёт. Провал по
критерию «маленький изолированный кусок».

## Риски

- **Чужой блоб/энтропия:** unprotect возвращает None — callers в _3
  уже обрабатывают; паритет сохранён.
- **64-битность указателей в BLOB:** в Rust blob-структура вручную
  (u32 len + ptr) — тест на большие данные (1 МБ) закрывает.
- **Профиль v3/v4 общий:** живая проверка только на чтение
  существующего .keystore; печать нового ключа не触发ать.

## Критерии приёмки

1. cargo test cc-crypto зелёный (round-trip, entropy, мусор).
2. pytest моста зелёный, включая кросс-совместимость с ctypes-реализацией
   _3 в обе стороны.
3. Полный pytest 1437+ зелёный, ruff чист.
4. Живая проверка: v4 стартует, существующий .keystore расшифровывается,
   сохранённые пароли доступны (только чтение).
5. Коммит + merge в master + запись в AGENTS.md.
