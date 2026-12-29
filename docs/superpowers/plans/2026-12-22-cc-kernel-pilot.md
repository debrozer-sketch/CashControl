# cc-kernel Pilot Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Выделить чистое Sans-I/O ядро `cc-kernel`, покрыть пилотные модули `pg`, `update`, `scp`, `vnc` контрактами, свойствами proptest и точечными Kani-доказательствами, перевести адаптеры на ядро без изменения публичного поведения на валидных входах.

**Architecture:** Новый workspace-крейт `native/kernel` (`cc-kernel`) зависит только от `std`, без tokio/russh/tauri/Win32. Внутри доменные модули с публичным API (структурированные ошибки, валидированные newtype-типы), эталонными моделями только там, где реализация сложнее спецификации, и свойствами в `#[cfg(test)]`. Существующие крейты и Tauri-бэкенд становятся адаптерами и вызывают ядро. Kani-harness'ы под `#[cfg(kani)]` гоняются в GitHub Actions на Ubuntu; proptest-тесты и Clippy на Windows и Linux.

**Tech Stack:** Rust 2021, `std` only, `proptest 1.x` (dev-dependency), Kani (bounded model checker в CI), Clippy, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-22-cc-kernel-design.md`

## Global Constraints

- Пакет называется `cc-kernel`, каталог `native/kernel`, член workspace `native/Cargo.toml`.
- Базовые зависимости `cc-kernel`: только `std`. `proptest` только в `[dev-dependencies]`. Криптографические крейты в базовые зависимости не входят.
- В `native/kernel/src/lib.rs`: `#![forbid(unsafe_code)]` и `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]`; для тестов точечное послабление через `cfg_attr(test, allow(...))`.
- Публичный API ядра не использует `debug_assert!` на внешнем вводе: только структурированные ошибки и `Result`. `debug_assert!` допустим только во внутренних хелперах.
- Реализация ядра не использует `std::path::Path`/`PathBuf` для валидации путей: разбор путей ручной, по правилам Windows, одинаковый на всех ОС.
- Слой `model` компилируется только под `#[cfg(any(test, kani))]` и в продакшен не попадает.
- Существующие публичные сигнатуры адаптеров сохраняются, кроме точечных изменений, явно описанных в задачах. На валидных входах результат байт-в-байт совпадает со старым.
- Валидные входы для differential-свойств: для `decode_numeric` это канонический вывод PostgreSQL numeric (sign из `0x0000|0x4000|0xC000|0xD000|0xF000`, `nd >= 0`, `len == 8 + 2*nd`, разряды `0..=9999`, `dscale >= 0`, для `nd == 0` weight не используется).
- Сборка и тесты Rust: `cargo +stable-x86_64-pc-windows-gnu ...` с PATH w64devkit и self-contained, как в `AGENTS.md`; после первичного `cargo fetch` для `proptest` допустим `--offline`. В задачах команды даны без префикса PATH, исполнитель добавляет его как в `AGENTS.md`.
- Имена тестов: `prop_*` для proptest-свойств, `regress_*` для регресс-тестов, `proof_*` для Kani.
- Файлы `native/kernel/**/proptest-regressions/*.txt` коммитятся вместе с кодом.
- В рабочем дереве уже есть незакоммиченные правки пользователя (в том числе `tauri-ui/src-tauri/Cargo.lock`, `tauri-ui/src-tauri/Cargo.toml`, `docs/backlog.md` и другие). Не коммитить их вместе с задачами: перед каждым коммитом проверять `git diff --cached --stat`, для файлов с чужими правками использовать `git add -p` или коммитить только свои hunks; в каждом коммите только файлы задачи.

---

### Task 0: Каркас крейта, правила, CI

**Files:**
- Modify: `native/Cargo.toml`
- Create: `native/kernel/Cargo.toml`
- Create: `native/kernel/src/lib.rs`
- Create: `native/kernel/README.md`
- Create: `.github/workflows/kernel.yml`
- Modify: `AGENTS.md` (добавить раздел в конец файла)

**Interfaces:**
- Produces: workspace-член `native/kernel`, пакет `cc-kernel`; crate-level линты; CI workflow `kernel`.

- [x] **Step 1: Добавить `kernel` в workspace**

В `native/Cargo.toml` заменить строку `members = [...]`:

```toml
members = ["core", "crypto", "ssh", "db", "kernel", "termui", "files", "publisher"]
```

- [x] **Step 2: Создать `native/kernel/Cargo.toml`**

```toml
[package]
name = "cc-kernel"
version.workspace = true
edition.workspace = true

[dependencies]

[dev-dependencies]
proptest = { version = "1.12.0", default-features = false, features = ["std"] }
```

- [x] **Step 3: Создать `native/kernel/src/lib.rs`**

```rust
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

//! Чистое Sans-I/O ядро CashControl4: алгоритмы без сети, ФС и Win32.
```

- [x] **Step 4: Создать `native/kernel/README.md`**

```markdown
# cc-kernel

Чистое вычислительное ядро CashControl4. Зависимости: только `std`.
Здесь живут алгоритмы, которые можно проверить без ОС, сети и UI.

## Граница доверия

Внутри ядра доказываются и тестируются: отсутствие паник на произвольном вводе,
формат и границы результатов, алгебраические, round-trip и
метаморфические свойства, инварианты валидированных типов (`Version`,
`SafeRelPath`, `ScpHeader`, `RectPatch`).

Вне ядра и не доказываются: файловая система, проверка reparse points после
валидации пути, TOCTOU между проверкой и записью, регистронезависимые коллизии
имён в одном архиве, сеть, SSH, Win32, Tauri. Их обеспечивают адаптеры
(`cc-db`, `cc-ssh`, `cc-core`, `tauri-ui/src-tauri`) и тесты адаптеров.

## Правила

- Публичный API не паникует на внешнем вводе: только `Result` со
  структурированной ошибкой.
- `debug_assert!` допустим только во внутренних хелперах после проверки
  предусловий на входе.
- `model` компилируется только под `#[cfg(any(test, kani))]`.
- Изменения контрактов, `model`, `kani::assume` и `#[allow(...)]` требуют
  подтверждения человека.
```

- [x] **Step 5: Создать `.github/workflows/kernel.yml`**

```yaml
name: kernel

on:
  push:
    paths:
      - "native/kernel/**"
      - "native/Cargo.toml"
      - "native/Cargo.lock"
      - ".github/workflows/kernel.yml"
  pull_request:
    paths:
      - "native/kernel/**"
      - "native/Cargo.toml"
      - "native/Cargo.lock"
      - ".github/workflows/kernel.yml"
  workflow_dispatch:

jobs:
  test:
    strategy:
      fail-fast: false
      matrix:
        os: [windows-latest, ubuntu-latest]
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: clippy
      - run: cargo test -p cc-kernel --manifest-path native/Cargo.toml
      - run: cargo clippy -p cc-kernel --manifest-path native/Cargo.toml -- -D warnings

  kani:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: model-checking/kani-github-action@v1
        with:
          command: cargo-kani
          args: -p cc-kernel
          working-directory: ./native
```

- [x] **Step 6: Дополнить `AGENTS.md`**

В конец файла добавить раздел:

```markdown

### Ядро cc-kernel: границы и контракты
- Чистая алгоритмическая логика (разбор протоколов, форматов, путей, версий,
  путей патчей) живёт в `native/kernel` (`cc-kernel`), без tokio, russh, tauri,
  Win32 и без сети/ФС. Адаптеры в других крейтах только вызывают ядро и делают IO.
- Публичные функции ядра не паникуют на внешнем вводе: структурированные ошибки
  и `Result`; `debug_assert!` только во внутренних хелперах.
- Валидация путей в ядре ручная и не зависит от ОС; `std::path::Path` в ядре не
  используется.
- Слой `model` только под `#[cfg(any(test, kani))]`.
- Изменения контрактов, `model.rs`, `kani::assume` и `#[allow(...)]` в ядре
  требуют явного подтверждения человека. Нельзя «чинить» падающую проверку
  ослаблением постусловия или добавлением `assume`.
- Тесты: `prop_*` (proptest), `regress_*` (регрессии), `proof_*` (Kani).
  Файлы `proptest-regressions/*.txt` коммитятся.
```

- [x] **Step 7: Скачать proptest и проверить офлайн-сборку**

Run:
```powershell
cargo +stable-x86_64-pc-windows-gnu fetch --manifest-path native\Cargo.toml
$env:PATH = "D:\Project\CashControl4\tools\w64devkit\w64devkit\bin;$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$env:PATH"
cargo +stable-x86_64-pc-windows-gnu test -p cc-kernel --offline --manifest-path native\Cargo.toml
cargo +stable-x86_64-pc-windows-gnu clippy -p cc-kernel --offline --manifest-path native\Cargo.toml -- -D warnings
```
Expected: обе команды завершаются успешно (0 тестов).

- [x] **Step 8: Commit**

```bash
git add native/Cargo.toml native/kernel .github/workflows/kernel.yml AGENTS.md
git commit -m "feat(kernel): каркас cc-kernel, линты, CI и правила ядра"
```

---

### Task 1: `pg` — PostgreSQL numeric и bounds-checked примитивы

**Files:**
- Create: `native/kernel/src/pg/mod.rs`
- Create: `native/kernel/src/pg/numeric.rs`
- Create: `native/kernel/src/pg/numeric_model.rs`
- Create: `native/kernel/src/pg/numeric_props.rs`
- Create: `native/kernel/src/pg/numeric_kani.rs`
- Create: `native/kernel/src/pg/wire.rs`
- Modify: `native/kernel/src/lib.rs` (добавить `pub mod pg;`)
- Modify: `native/db/Cargo.toml` (добавить `cc-kernel = { path = "../kernel" }`)
- Modify: `native/db/src/decode.rs`

**Interfaces:**
- Produces:
  - `cc_kernel::pg::{WireError, decode_numeric, NumericError, NumericView}`
  - `cc_kernel::pg::wire::{u8, i16, i32, i64, u32, f32, f64, slice}`
  - `NumericView::parse(&[u8]) -> Result<NumericView<'_>, NumericError>`, `NumericView::format(&self) -> Result<String, NumericError>`
  - `decode_numeric(&[u8]) -> Result<String, NumericError>`
- Consumes: ничего из предыдущих задач, кроме `cc-kernel`.

- [x] **Step 1: Создать `native/kernel/src/pg/wire.rs`**

```rust
use super::WireError;

pub fn u8(b: &[u8]) -> Result<u8, WireError> {
    b.first().copied().ok_or(WireError::TooShort { expected: 1, got: b.len() })
}

pub fn u16(b: &[u8]) -> Result<u16, WireError> {
    let a: [u8; 2] = b.try_into().map_err(|_| WireError::TooShort { expected: 2, got: b.len() })?;
    Ok(u16::from_be_bytes(a))
}

pub fn i16(b: &[u8]) -> Result<i16, WireError> {
    let a: [u8; 2] = b.try_into().map_err(|_| WireError::TooShort { expected: 2, got: b.len() })?;
    Ok(i16::from_be_bytes(a))
}

pub fn i32(b: &[u8]) -> Result<i32, WireError> {
    let a: [u8; 4] = b.try_into().map_err(|_| WireError::TooShort { expected: 4, got: b.len() })?;
    Ok(i32::from_be_bytes(a))
}

pub fn i64(b: &[u8]) -> Result<i64, WireError> {
    let a: [u8; 8] = b.try_into().map_err(|_| WireError::TooShort { expected: 8, got: b.len() })?;
    Ok(i64::from_be_bytes(a))
}

pub fn u32(b: &[u8]) -> Result<u32, WireError> {
    let a: [u8; 4] = b.try_into().map_err(|_| WireError::TooShort { expected: 4, got: b.len() })?;
    Ok(u32::from_be_bytes(a))
}

pub fn f32(b: &[u8]) -> Result<f32, WireError> {
    let a: [u8; 4] = b.try_into().map_err(|_| WireError::TooShort { expected: 4, got: b.len() })?;
    Ok(f32::from_be_bytes(a))
}

pub fn f64(b: &[u8]) -> Result<f64, WireError> {
    let a: [u8; 8] = b.try_into().map_err(|_| WireError::TooShort { expected: 8, got: b.len() })?;
    Ok(f64::from_be_bytes(a))
}

pub fn slice<'a>(b: &'a [u8], start: usize, len: usize) -> Result<&'a [u8], WireError> {
    let end = start.checked_add(len).ok_or(WireError::TooShort { expected: usize::MAX, got: b.len() })?;
    b.get(start..end).ok_or(WireError::TooShort { expected: end, got: b.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_big_endian_and_rejects_short() {
        assert_eq!(i32(&[0, 0, 0, 7]).unwrap(), 7);
        assert!(i16(&[1]).is_err());
        assert!(u16(&[0, 5]).unwrap() == 5);
        assert!(slice(&[1, 2, 3], 2, 5).is_err());
        assert!(slice(&[1, 2, 3], usize::MAX, 1).is_err());
    }
}
```

- [x] **Step 2: Создать `native/kernel/src/pg/mod.rs`**

```rust
pub mod wire;

mod numeric;
#[cfg(any(test, kani))]
mod numeric_model;
#[cfg(test)]
mod numeric_props;
#[cfg(kani)]
mod numeric_kani;

pub use numeric::{decode_numeric, NumericError, NumericView};

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    TooShort { expected: usize, got: usize },
    Invalid(&'static str),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::TooShort { expected, got } => {
                write!(f, "слишком короткий буфер: нужно {expected}, есть {got}")
            }
            WireError::Invalid(msg) => write!(f, "некорректные данные: {msg}"),
        }
    }
}

impl std::error::Error for WireError {}

impl From<WireError> for NumericError {
    fn from(e: WireError) -> Self {
        match e {
            WireError::TooShort { .. } => NumericError::TooShort,
            WireError::Invalid(_) => NumericError::InvalidLength,
        }
    }
}
```

- [x] **Step 3: Создать `native/kernel/src/pg/numeric.rs` (с тестом-заглушкой)**

Сначала создать файл с публичными типами и одной проверкой, затем реализовать.

```rust
use super::wire;

pub const MAX_OUTPUT_BYTES: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    Pos,
    Neg,
    NaN,
    Infinity,
    NegInfinity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NumericError {
    TooShort,
    InvalidLength,
    InvalidSign(u16),
    InvalidDigit { index: usize, value: u16 },
    NegativeDscale(i16),
    OutputTooLarge { estimated: usize },
}

impl std::fmt::Display for NumericError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NumericError::TooShort => write!(f, "numeric: буфер короче 8 байт"),
            NumericError::InvalidLength => write!(f, "numeric: длина не соответствует ndigits"),
            NumericError::InvalidSign(s) => write!(f, "numeric: неизвестный sign 0x{s:04x}"),
            NumericError::InvalidDigit { index, value } => {
                write!(f, "numeric: разряд {index} вне 0..=9999: {value}")
            }
            NumericError::NegativeDscale(d) => write!(f, "numeric: отрицательный dscale {d}"),
            NumericError::OutputTooLarge { estimated } => {
                write!(f, "numeric: результат слишком большой ({estimated} байт)")
            }
        }
    }
}

impl std::error::Error for NumericError {}

#[derive(Debug, Clone, Copy)]
pub struct NumericView<'a> {
    sign: Sign,
    weight: i16,
    dscale: u16,
    digits: &'a [u8],
}

impl<'a> NumericView<'a> {
    pub fn parse(b: &'a [u8]) -> Result<Self, NumericError> {
        if b.len() < 8 {
            return Err(NumericError::TooShort);
        }
        let nd = wire::i16(wire::slice(b, 0, 2)?)?;
        let weight = wire::i16(wire::slice(b, 2, 2)?)?;
        let sign_raw = wire::u16(wire::slice(b, 4, 2)?)?;
        let dscale_raw = wire::i16(wire::slice(b, 6, 2)?)?;
        let sign = match sign_raw {
            0xC000 => return Ok(Self { sign: Sign::NaN, weight: 0, dscale: 0, digits: &[] }),
            0xD000 => return Ok(Self { sign: Sign::Infinity, weight: 0, dscale: 0, digits: &[] }),
            0xF000 => return Ok(Self { sign: Sign::NegInfinity, weight: 0, dscale: 0, digits: &[] }),
            0x0000 => Sign::Pos,
            0x4000 => Sign::Neg,
            other => return Err(NumericError::InvalidSign(other)),
        };
        if nd < 0 {
            return Err(NumericError::InvalidLength);
        }
        let nd_usize = nd as usize;
        let expected = 8 + nd_usize * 2;
        if b.len() != expected {
            return Err(NumericError::InvalidLength);
        }
        if dscale_raw < 0 {
            return Err(NumericError::NegativeDscale(dscale_raw));
        }
        let digits = wire::slice(b, 8, nd_usize * 2)?;
        let view = Self { sign, weight, dscale: dscale_raw as u16, digits };
        for i in 0..nd_usize {
            let v = view.digit(i as i32);
            if v > 9999 {
                return Err(NumericError::InvalidDigit { index: i, value: v });
            }
        }
        Ok(view)
    }

    fn digit(&self, i: i32) -> u16 {
        if i < 0 {
            return 0;
        }
        let idx = i as usize;
        let start = match idx.checked_mul(2) {
            Some(v) => v,
            None => return 0,
        };
        let end = match start.checked_add(2) {
            Some(v) => v,
            None => return 0,
        };
        let bytes = match self.digits.get(start..end) {
            Some(b) => b,
            None => return 0,
        };
        match <[u8; 2]>::try_from(bytes) {
            Ok(a) => u16::from_be_bytes(a),
            Err(_) => 0,
        }
    }

    fn is_zero(&self) -> bool {
        self.digits.chunks_exact(2).all(|c| c.iter().all(|&b| b == 0))
    }

    pub fn format(&self) -> Result<String, NumericError> {
        use std::fmt::Write as _;
        match self.sign {
            Sign::NaN => return Ok("NaN".into()),
            Sign::Infinity => return Ok("Infinity".into()),
            Sign::NegInfinity => return Ok("-Infinity".into()),
            _ => {}
        }
        let int_groups = if self.weight < 0 { 1usize } else { self.weight as usize + 1 };
        let int_len = if self.weight < 0 {
            1
        } else {
            int_groups.saturating_mul(4)
        };
        let frac_len = self.dscale as usize;
        let sign_len = usize::from(self.sign == Sign::Neg && !self.is_zero());
        let dot_len = usize::from(frac_len > 0);
        let estimated = sign_len
            .saturating_add(int_len)
            .saturating_add(dot_len)
            .saturating_add(frac_len);
        if estimated > MAX_OUTPUT_BYTES {
            return Err(NumericError::OutputTooLarge { estimated });
        }
        let mut s = String::with_capacity(estimated);
        if sign_len == 1 {
            s.push('-');
        }
        if self.weight < 0 || self.digits.is_empty() || self.is_zero() {
            s.push('0');
        } else {
            for i in 0..=self.weight as i32 {
                let d = self.digit(i);
                if i == 0 {
                    let _ = write!(s, "{d}");
                } else {
                    let _ = write!(s, "{d:04}");
                }
            }
        }
        if frac_len > 0 {
            s.push('.');
            let mut i = self.weight as i32 + 1;
            let mut left = frac_len;
            while left > 0 {
                let d = self.digit(i);
                let group = format!("{d:04}");
                let take = left.min(4);
                if let Some(part) = group.get(..take) {
                    s.push_str(part);
                }
                left -= take;
                i += 1;
            }
        }
        Ok(s)
    }
}

pub fn decode_numeric(b: &[u8]) -> Result<String, NumericError> {
    NumericView::parse(b)?.format()
}
```

Примечание для исполнителя: в `format` знак `-` для отрицательного нуля не выводится (`sign_len` учитывает `is_zero`), а специальные значения проверяются до разбора цифр. Если тест из Step 4 покажет расхождение, исправлять реализацию, а не тест.

- [x] **Step 4: Создать `native/kernel/src/pg/numeric_model.rs`**

```rust
use super::numeric::{Sign, MAX_OUTPUT_BYTES};

#[derive(Debug, Clone)]
pub struct ModelNumeric {
    pub sign: Sign,
    pub weight: i16,
    pub dscale: u16,
    pub digits: Vec<u16>,
}

impl ModelNumeric {
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(8 + self.digits.len() * 2);
        v.extend((self.digits.len() as i16).to_be_bytes());
        v.extend(self.weight.to_be_bytes());
        let raw = match self.sign {
            Sign::Pos => 0x0000u16,
            Sign::Neg => 0x4000,
            Sign::NaN => 0xC000,
            Sign::Infinity => 0xD000,
            Sign::NegInfinity => 0xF000,
        };
        v.extend(raw.to_be_bytes());
        v.extend((self.dscale as i16).to_be_bytes());
        for d in &self.digits {
            v.extend(d.to_be_bytes());
        }
        v
    }

    pub fn format_model(&self) -> Result<String, &'static str> {
        match self.sign {
            Sign::NaN => return Ok("NaN".into()),
            Sign::Infinity => return Ok("Infinity".into()),
            Sign::NegInfinity => return Ok("-Infinity".into()),
            _ => {}
        }
        let mut groups: Vec<String> = self.digits.iter().map(|d| format!("{d:04}")).collect();
        let int_groups = if self.weight < 0 { 0 } else { self.weight as usize + 1 };
        let mut int_part = String::new();
        if self.weight < 0 || self.digits.is_empty() {
            int_part.push('0');
        } else {
            for g in 0..int_groups {
                let raw = groups.get(g).cloned().unwrap_or_else(|| "0000".into());
                if g == 0 {
                    let trimmed = raw.trim_start_matches('0');
                    int_part.push_str(if trimmed.is_empty() { "0" } else { trimmed });
                } else {
                    int_part.push_str(&raw);
                }
            }
        }
        let mut frac = String::new();
        let mut g = self.weight as i32 + 1;
        while frac.len() < self.dscale as usize {
            let raw = if g >= 0 && (g as usize) < groups.len() {
                groups[g as usize].clone()
            } else {
                "0000".into()
            };
            frac.push_str(&raw);
            g += 1;
        }
        frac.truncate(self.dscale as usize);
        let zero = self.digits.iter().all(|&d| d == 0) || self.digits.is_empty();
        let mut out = String::new();
        if self.sign == Sign::Neg && !zero {
            out.push('-');
        }
        out.push_str(&int_part);
        if self.dscale > 0 {
            out.push('.');
            out.push_str(&frac);
        }
        if out.len() > MAX_OUTPUT_BYTES {
            return Err("too large");
        }
        Ok(out)
    }
}

pub fn valid_canonical(m: &ModelNumeric) -> bool {
    if m.digits.len() > i16::MAX as usize || m.dscale > i16::MAX as u16 {
        return false;
    }
    if let Some(&first) = m.digits.first() {
        if first == 0 || first > 9999 {
            return false;
        }
    }
    m.digits.iter().all(|&d| d <= 9999)
}
```

- [x] **Step 5: Создать `native/kernel/src/pg/numeric_props.rs`**

```rust
use proptest::prelude::*;

use super::numeric::{decode_numeric, NumericError, Sign};
use super::numeric_model::{valid_canonical, ModelNumeric};

fn legacy_decode_numeric(b: &[u8]) -> String {
    if b.len() < 8 {
        return String::new();
    }
    let nd = i16::from_be_bytes([b[0], b[1]]) as i32;
    let weight = i16::from_be_bytes([b[2], b[3]]) as i32;
    let sign = u16::from_be_bytes([b[4], b[5]]);
    let dscale = i16::from_be_bytes([b[6], b[7]]).max(0) as usize;
    match sign {
        0xC000 => return "NaN".into(),
        0xD000 => return "Infinity".into(),
        0xF000 => return "-Infinity".into(),
        _ => {}
    }
    let digit = |i: i32| -> u16 {
        if i >= 0 && i < nd {
            let o = 8 + (i as usize) * 2;
            u16::from_be_bytes([b[o], b[o + 1]])
        } else {
            0
        }
    };
    let mut s = String::new();
    if sign == 0x4000 {
        s.push('-');
    }
    if weight < 0 {
        s.push('0');
    } else {
        for i in 0..=weight {
            if i == 0 {
                s.push_str(&digit(i).to_string());
            } else {
                s.push_str(&format!("{:04}", digit(i)));
            }
        }
    }
    if dscale > 0 {
        s.push('.');
        let mut frac = String::new();
        let mut i = weight + 1;
        while frac.len() < dscale {
            frac.push_str(&format!("{:04}", digit(i)));
            i += 1;
        }
        s.push_str(&frac[..dscale]);
    }
    s
}

fn sign_code(s: Sign) -> u16 {
    match s {
        Sign::Pos => 0x0000,
        Sign::Neg => 0x4000,
        Sign::NaN => 0xC000,
        Sign::Infinity => 0xD000,
        Sign::NegInfinity => 0xF000,
    }
}

proptest! {
    #[test]
    fn prop_never_panics_on_arbitrary_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..80)) {
        let _ = decode_numeric(&bytes);
    }

    #[test]
    fn prop_matches_model_and_legacy(
        weight in -3i16..=4,
        dscale in 0u16..=10,
        sign in prop_oneof![Just(Sign::Pos), Just(Sign::Neg)],
        nd in 0usize..=5,
        first in 1u16..=9999,
        rest in proptest::collection::vec(0u16..=9999, 0..=4),
    ) {
        let mut digits = Vec::new();
        if nd > 0 {
            digits.push(first);
            for i in 0..(nd - 1).min(rest.len()) {
                digits.push(rest[i]);
            }
        }
        let m = ModelNumeric { sign, weight, dscale, digits };
        prop_assume!(valid_canonical(&m));
        prop_assume!(dscale <= 10);
        let bytes = m.encode();
        let got = decode_numeric(&bytes).expect("canonical numeric must decode");
        let expected = m.format_model().expect("model must format");
        prop_assert_eq!(&got, &expected);
        prop_assert_eq!(&got, &legacy_decode_numeric(&bytes));
        prop_assert!(!got.starts_with("-0") || got.starts_with("-0."));
        if dscale == 0 {
            prop_assert!(!got.contains('.'));
        } else {
            let frac_len = got.rsplit('.').next().map(|x| x.len()).unwrap_or(0);
            prop_assert_eq!(frac_len, dscale as usize);
        }
    }
}

#[test]
fn regress_short_buffer_with_nd_is_error() {
    let mut b = vec![0u8; 8];
    b[0..2].copy_from_slice(&1i16.to_be_bytes());
    assert_eq!(decode_numeric(&b), Err(NumericError::InvalidLength));
}

#[test]
fn regress_digit_out_of_range_is_error() {
    let mut b = Vec::new();
    b.extend(1i16.to_be_bytes());
    b.extend(0i16.to_be_bytes());
    b.extend(0x0000u16.to_be_bytes());
    b.extend(0i16.to_be_bytes());
    b.extend(10_000u16.to_be_bytes());
    assert_eq!(
        decode_numeric(&b),
        Err(NumericError::InvalidDigit { index: 0, value: 10_000 })
    );
}

#[test]
fn regress_zero_with_weight_is_zero() {
    let m = ModelNumeric { sign: Sign::Pos, weight: 3, dscale: 2, digits: vec![] };
    assert_eq!(decode_numeric(&m.encode()).unwrap(), "0.00");
}

#[test]
fn regress_negative_zero_has_no_minus() {
    let m = ModelNumeric { sign: Sign::Neg, weight: 0, dscale: 2, digits: vec![0] };
    assert_eq!(decode_numeric(&m.encode()).unwrap(), "0.00");
}

#[test]
fn regress_huge_weight_is_rejected() {
    let mut b = Vec::new();
    b.extend(1i16.to_be_bytes());
    b.extend(i16::MAX.to_be_bytes());
    b.extend(0x0000u16.to_be_bytes());
    b.extend(0i16.to_be_bytes());
    b.extend(1u16.to_be_bytes());
    assert!(matches!(decode_numeric(&b), Err(NumericError::OutputTooLarge { .. })));
}

#[test]
fn regress_trailing_bytes_rejected() {
    let m = ModelNumeric { sign: Sign::Pos, weight: 0, dscale: 0, digits: vec![7] };
    let mut b = m.encode();
    b.push(0);
    assert_eq!(decode_numeric(&b), Err(NumericError::InvalidLength));
}
```

- [x] **Step 6: Создать `native/kernel/src/pg/numeric_kani.rs`**

```rust
#![allow(clippy::indexing_slicing)]

use super::numeric::decode_numeric;

#[kani::proof]
fn proof_decode_numeric_no_panic() {
    const MAX: usize = 32;
    let buf: [u8; MAX] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= MAX);
    let _ = decode_numeric(&buf[..len]);
}
```

- [x] **Step 7: Подключить `pub mod pg;` и запустить тесты**

В `native/kernel/src/lib.rs` добавить `pub mod pg;`.

Run:
```powershell
$env:PATH = "D:\Project\CashControl4\tools\w64devkit\w64devkit\bin;$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$env:PATH"
cargo +stable-x86_64-pc-windows-gnu test -p cc-kernel --offline --manifest-path native\Cargo.toml
```
Expected: PASS. Если proptest нашёл контрпример, сохранить `proptest-regressions` и поправить реализацию.

- [x] **Step 8: Перевести `cc-db` на ядро и убрать паники `decode_inner`**

В `native/db/Cargo.toml` добавить:
```toml
cc-kernel = { path = "../kernel" }
```

В `native/db/src/decode.rs`:
1. Заменить `catch_unwind`-обёртку и `decode_inner` на `Result<CellValue, cc_kernel::pg::WireError>`:
```rust
pub fn decode(ty: &Type, raw: &[u8]) -> CellValue {
    decode_inner(ty, raw).unwrap_or_else(|_| text_or_bytes(raw))
}

fn decode_inner(ty: &Type, raw: &[u8]) -> Result<CellValue, cc_kernel::pg::WireError> {
    use cc_kernel::pg::wire;
    use cc_kernel::pg::WireError;
    if let PgKind::Array(_) = ty.kind() {
        return decode_array(raw);
    }
    if let PgKind::Domain(inner) = ty.kind() {
        return Ok(decode(inner, raw));
    }
    if let PgKind::Enum(_) = ty.kind() {
        return Ok(text_or_bytes(raw));
    }
    let cell = match *ty {
        Type::BOOL => CellValue::Bool(wire::u8(raw)? != 0),
        Type::INT2 => CellValue::Int(wire::i16(raw)? as i64),
        Type::INT4 => CellValue::Int(wire::i32(raw)? as i64),
        Type::INT8 => CellValue::Int(wire::i64(raw)?),
        Type::OID => CellValue::Int(wire::u32(raw)? as i64),
        Type::FLOAT4 => {
            let f = wire::f32(raw)?;
            CellValue::Float(f.to_string().parse::<f64>().unwrap_or(f as f64))
        }
        Type::FLOAT8 => CellValue::Float(wire::f64(raw)?),
        Type::NUMERIC => match cc_kernel::pg::decode_numeric(raw) {
            Ok(s) => CellValue::Decimal(s),
            Err(_) => return Err(WireError::Invalid("numeric")),
        },
        Type::MONEY => {
            let c = wire::i64(raw)?;
            let a = c.unsigned_abs();
            CellValue::Text(format!(
                "{}{}.{:02}",
                if c < 0 { "-" } else { "" },
                a / 100,
                a % 100
            ))
        }
        Type::BYTEA => CellValue::Bytes(raw.to_vec()),
        Type::JSON => match serde_json::from_slice::<serde_json::Value>(raw) {
            Ok(v) => json_cell(v),
            Err(_) => text_or_bytes(raw),
        },
        Type::JSONB => match serde_json::from_slice::<serde_json::Value>(raw.get(1..).unwrap_or(&[])) {
            Ok(v) => json_cell(v),
            Err(_) => text_or_bytes(raw),
        },
        Type::DATE => {
            let d = wire::i32(raw)?;
            if d == i32::MAX || d == i32::MIN {
                CellValue::Text(if d > 0 { "infinity" } else { "-infinity" }.into())
            } else {
                pg_epoch()
                    .checked_add_signed(ChronoDuration::days(d as i64))
                    .map(CellValue::Date)
                    .unwrap_or_else(|| CellValue::Text(format!("date({d})")))
            }
        }
        Type::TIME => {
            let us = wire::i64(raw)?;
            NaiveTime::from_num_seconds_from_midnight_opt(
                (us / 1_000_000) as u32,
                ((us % 1_000_000) * 1000) as u32,
            )
            .map(CellValue::Time)
            .unwrap_or(CellValue::Text(us.to_string()))
        }
        Type::TIMETZ => {
            let us = wire::i64(wire::slice(raw, 0, 8)?)?;
            let zone = wire::i32(wire::slice(raw, 8, 4)?)?;
            let t = NaiveTime::from_num_seconds_from_midnight_opt((us / 1_000_000) as u32, 0)
                .map(|t| t.format("%H:%M:%S").to_string())
                .unwrap_or_default();
            let off = -zone;
            CellValue::Text(format!(
                "{t}{}{:02}:{:02}",
                if off < 0 { '-' } else { '+' },
                off.unsigned_abs() / 3600,
                (off.unsigned_abs() % 3600) / 60
            ))
        }
        Type::TIMESTAMP | Type::TIMESTAMPTZ => {
            let us = wire::i64(raw)?;
            if us == i64::MAX {
                CellValue::Text("infinity".into())
            } else if us == i64::MIN {
                CellValue::Text("-infinity".into())
            } else {
                pg_epoch()
                    .and_hms_opt(0, 0, 0)
                    .ok_or(WireError::Invalid("pg_epoch"))?
                    .checked_add_signed(ChronoDuration::microseconds(us))
                    .map(CellValue::Timestamp)
                    .unwrap_or_else(|| CellValue::Text(format!("timestamp({us})")))
            }
        }
        Type::INTERVAL => CellValue::Text(interval_text(raw)?),
        Type::UUID => {
            if raw.len() != 16 {
                return Err(WireError::Invalid("uuid length"));
            }
            let h = hex(raw);
            CellValue::Text(format!(
                "{}-{}-{}-{}-{}",
                &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]
            ))
        }
        Type::INET | Type::CIDR => {
            if raw.len() < 4 {
                return Err(WireError::Invalid("inet header"));
            }
            let (fam, bits, is_cidr, n) = (raw[0], raw[1], raw[2], raw[3] as usize);
            let a = wire::slice(raw, 4, n)?;
            let addr = match fam {
                2 if a.len() == 4 => std::net::Ipv4Addr::new(a[0], a[1], a[2], a[3]).to_string(),
                3 if a.len() == 16 => {
                    let mut o = [0u8; 16];
                    o.copy_from_slice(a);
                    std::net::Ipv6Addr::from(o).to_string()
                }
                _ => return Err(WireError::Invalid("inet address")),
            };
            let max = if fam == 2 { 32 } else { 128 };
            if is_cidr == 0 && bits == max {
                CellValue::Text(addr)
            } else {
                CellValue::Text(format!("{addr}/{bits}"))
            }
        }
        Type::MACADDR => CellValue::Text(
            raw.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":"),
        ),
        Type::CHAR => CellValue::Text((wire::u8(raw)? as char).to_string()),
        _ => text_or_bytes(raw),
    };
    Ok(cell)
}
```
2. Удалить старые `be_i16`/`be_i32`/`be_i64` (оставить `hex` и `pg_epoch`). `decode_array` и `interval_text` перевести на `Result` и `wire`:
```rust
fn interval_text(b: &[u8]) -> Result<String, cc_kernel::pg::WireError> {
    use cc_kernel::pg::wire;
    let micros = wire::i64(wire::slice(b, 0, 8)?)?;
    let days = wire::i32(wire::slice(b, 8, 4)?)?;
    let months = wire::i32(wire::slice(b, 12, 4)?)?;
    // остальное тело функции без изменений, кроме убранного unwrap
    let mut parts = vec![];
    let (y, m) = (months / 12, months % 12);
    if y != 0 { parts.push(format!("{y} year{}", if y.abs() == 1 { "" } else { "s" })); }
    if m != 0 { parts.push(format!("{m} mon{}", if m.abs() == 1 { "" } else { "s" })); }
    if days != 0 { parts.push(format!("{days} day{}", if days.abs() == 1 { "" } else { "s" })); }
    if micros != 0 || parts.is_empty() {
        let neg = micros < 0;
        let a = micros.unsigned_abs();
        let (h, rem) = (a / 3_600_000_000, a % 3_600_000_000);
        let (mi, rem) = (rem / 60_000_000, rem % 60_000_000);
        let (s, us) = (rem / 1_000_000, rem % 1_000_000);
        let mut t = format!("{}{:02}:{:02}:{:02}", if neg { "-" } else { "" }, h, mi, s);
        if us != 0 { t.push_str(format!(".{us:06}").trim_end_matches('0')); }
        parts.push(t);
    }
    Ok(parts.join(" "))
}

fn decode_array(raw: &[u8]) -> Result<CellValue, cc_kernel::pg::WireError> {
    use cc_kernel::pg::wire;
    use cc_kernel::pg::WireError;
    if raw.len() < 12 {
        return Ok(CellValue::Json(serde_json::Value::Array(vec![])));
    }
    let ndim = wire::i32(wire::slice(raw, 0, 4)?)?;
    if ndim < 0 {
        return Err(WireError::Invalid("array ndim"));
    }
    let elem_oid = wire::u32(wire::slice(raw, 8, 4)?)?;
    let elem_ty = Type::from_oid(elem_oid);
    let mut pos = 12usize;
    let mut dims = Vec::new();
    for _ in 0..ndim as usize {
        let d = wire::i32(wire::slice(raw, pos, 4)?)?;
        pos = pos.checked_add(8).ok_or(WireError::Invalid("array pos"))?;
        if pos > raw.len() {
            return Err(WireError::Invalid("array dims"));
        }
        dims.push(d.max(0) as usize);
    }
    if dims.is_empty() {
        return Ok(CellValue::Json(serde_json::Value::Array(vec![])));
    }
    fn build(
        raw: &[u8],
        pos: &mut usize,
        dims: &[usize],
        ty: &Option<Type>,
    ) -> Result<serde_json::Value, cc_kernel::pg::WireError> {
        use cc_kernel::pg::wire;
        use cc_kernel::pg::WireError;
        let mut out = Vec::with_capacity(dims[0]);
        for _ in 0..dims[0] {
            if dims.len() > 1 {
                out.push(build(raw, pos, &dims[1..], ty)?);
            } else {
                let len = wire::i32(wire::slice(raw, *pos, 4)?)?;
                *pos = (*pos).checked_add(4).ok_or(WireError::Invalid("array len"))?;
                if len < 0 {
                    out.push(serde_json::Value::Null);
                } else {
                    let l = len as usize;
                    let el = wire::slice(raw, *pos, l)?;
                    *pos = (*pos).checked_add(l).ok_or(WireError::Invalid("array body"))?;
                    out.push(match ty {
                        Some(t) => to_json(decode(t, el)),
                        None => to_json(text_or_bytes(el)),
                    });
                }
            }
        }
        Ok(serde_json::Value::Array(out))
    }
    let value = build(raw, &mut pos, &dims, &elem_ty)?;
    Ok(CellValue::Json(value))
}
```
3. Сохранить публичную `pub fn decode_numeric(b: &[u8]) -> String` как обёртку для существующих тестов:
```rust
pub fn decode_numeric(b: &[u8]) -> String {
    cc_kernel::pg::decode_numeric(b).unwrap_or_default()
}
```
4. Добавить регресс-тест в `native/db/src/decode.rs`:
```rust
#[test]
fn regress_short_buffers_do_not_panic() {
    for ty in [Type::BOOL, Type::INT2, Type::INT4, Type::INT8, Type::OID, Type::FLOAT4, Type::FLOAT8, Type::MONEY, Type::DATE, Type::TIME, Type::TIMETZ, Type::TIMESTAMP, Type::INTERVAL, Type::UUID, Type::INET, Type::CHAR] {
        let _ = decode(&ty, &[]);
        let _ = decode(&ty, &[1, 2]);
    }
}
```
и тест `numeric_decoding` продолжает проходить; тест `array_decoding` тоже.

Run:
```powershell
cargo +stable-x86_64-pc-windows-gnu test -p cc-kernel -p cc-db --offline --manifest-path native\Cargo.toml
```
Expected: PASS. Note: тесты `cc-db` с живой БД не запускать без `CC4_DB_PASS_FILE`.

- [x] **Step 9: Commit**

```bash
git add native/kernel/src/lib.rs native/kernel/src/pg native/db/Cargo.toml native/db/src/decode.rs native/Cargo.lock
git commit -m "feat(kernel): pg numeric, bounds-checked wire и чистка decode в cc-db"
```

---

### Task 2: `update` — Version (SemVer), SafeRelPath, URL-политика

**Files:**
- Create: `native/kernel/src/update/mod.rs`
- Create: `native/kernel/src/update/version.rs`
- Create: `native/kernel/src/update/version_props.rs`
- Create: `native/kernel/src/update/path.rs`
- Create: `native/kernel/src/update/path_props.rs`
- Create: `native/kernel/src/update/url.rs`
- Create: `native/kernel/src/update/url_props.rs`
- Create: `native/kernel/src/update/path_kani.rs`
- Modify: `native/kernel/src/lib.rs` (`pub mod update;`)
- Modify: `tauri-ui/src-tauri/Cargo.toml` (`cc-kernel = { path = "../../native/kernel" }`)
- Modify: `tauri-ui/src-tauri/src/updater.rs`

**Interfaces:**
- Produces:
  - `cc_kernel::update::{Version, VersionError, SafeRelPath, PathError, UrlError, join_source, resolve_item_url}`
  - `Version::parse(&str) -> Result<Version, VersionError>`, `Version: Ord + Display`
  - `is_downgrade(cur: &Version, next: &Version) -> bool`
  - `SafeRelPath::parse(&str) -> Result<SafeRelPath, PathError>`, `SafeRelPath::segments(&self) -> &[String]`
  - `join_source(&str, &str) -> Result<String, UrlError>`, `resolve_item_url(&str, &str) -> Result<String, UrlError>`
- Consumes: `cc-kernel` каркас; `WireError` не нужен.

- [x] **Step 1: Создать `native/kernel/src/update/version.rs`**

```rust
use std::cmp::Ordering;
use std::fmt;

#[derive(Debug, Clone)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre: Vec<String>,
    build: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionError {
    Empty,
    TooManyComponents,
    BadNumber(String),
    BadPrerelease(String),
    BadBuild(String),
}

impl fmt::Display for VersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VersionError::Empty => write!(f, "пустая версия"),
            VersionError::TooManyComponents => write!(f, "больше трёх числовых компонентов"),
            VersionError::BadNumber(s) => write!(f, "некорректный номер: {s}"),
            VersionError::BadPrerelease(s) => write!(f, "некорректный prerelease: {s}"),
            VersionError::BadBuild(s) => write!(f, "некорректный build: {s}"),
        }
    }
}

impl std::error::Error for VersionError {}

fn is_numeric_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_pre_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn parse_ids(raw: &str, what: &str) -> Result<Vec<String>, VersionError> {
    if raw.is_empty() {
        return Err(if what == "pre" {
            VersionError::BadPrerelease(String::new())
        } else {
            VersionError::BadBuild(String::new())
        });
    }
    let ids: Vec<String> = raw.split('.').map(|s| s.to_string()).collect();
    for id in &ids {
        if !is_pre_id(id) {
            return Err(if what == "pre" {
                VersionError::BadPrerelease(id.clone())
            } else {
                VersionError::BadBuild(id.clone())
            });
        }
        if what == "pre" && is_numeric_id(id) && id.len() > 1 && id.starts_with('0') {
            return Err(VersionError::BadPrerelease(id.clone()));
        }
    }
    Ok(ids)
}

impl Version {
    pub fn parse(v: &str) -> Result<Self, VersionError> {
        let s = v.trim();
        if s.is_empty() {
            return Err(VersionError::Empty);
        }
        let (without_build, build) = match s.split_once('+') {
            Some((left, b)) => (left, Some(parse_ids(b, "build")?)),
            None => (s, None),
        };
        let (core, pre) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(parse_ids(p, "pre")?)),
            None => (without_build, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.is_empty() || parts.len() > 3 {
            return Err(VersionError::TooManyComponents);
        }
        let (mut major, mut minor, mut patch) = (0u64, 0u64, 0u64);
        for (i, p) in parts.iter().enumerate() {
            if p.is_empty() || !is_numeric_id(p) {
                return Err(VersionError::BadNumber((*p).to_string()));
            }
            let n = p.parse::<u64>().map_err(|_| VersionError::BadNumber((*p).to_string()))?;
            match i {
                0 => major = n,
                1 => minor = n,
                _ => patch = n,
            }
        }
        Ok(Self {
            major,
            minor,
            patch,
            pre: pre.unwrap_or_default(),
            build: build.unwrap_or_default(),
        })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| compare_pre(&self.pre, &other.pre))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

fn compare_pre(a: &[String], b: &[String]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (x, y) in a.iter().zip(b.iter()) {
                let ox = is_numeric_id(x);
                let oy = is_numeric_id(y);
                let ord = match (ox, oy) {
                    (true, true) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            a.len().cmp(&b.len())
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        if !self.build.is_empty() {
            write!(f, "+{}", self.build.join("."))?;
        }
        Ok(())
    }
}

pub fn is_downgrade(cur: &Version, next: &Version) -> bool {
    next < cur
}
```

- [x] **Step 2: Создать `native/kernel/src/update/version_props.rs`**

```rust
use proptest::prelude::*;

use super::version::{is_downgrade, Version, VersionError};

fn version_strategy() -> impl Strategy<Value = Version> {
    (
        0u64..10,
        0u64..10,
        0u64..10,
        proptest::collection::vec(
            prop_oneof![Just("rc1".to_string()), Just("alpha".to_string()), Just("1".to_string()), Just("2".to_string())],
            0..3,
        ),
    )
        .prop_map(|(major, minor, patch, pre)| {
            let mut s = format!("{major}.{minor}.{patch}");
            if !pre.is_empty() {
                s.push('-');
                s.push_str(&pre.join("."));
            }
            Version::parse(&s).unwrap()
        })
}

proptest! {
    #[test]
    fn prop_parse_never_panics(s in any::<String>()) {
        let _ = Version::parse(&s);
    }

    #[test]
    fn prop_roundtrip(v in version_strategy()) {
        let s = v.to_string();
        let back = Version::parse(&s).unwrap();
        prop_assert_eq!(back, v);
        prop_assert_eq!(&back.to_string(), &s);
    }

    #[test]
    fn prop_order_antisymmetric(a in version_strategy(), b in version_strategy()) {
        prop_assert_eq!(a.cmp(&b).reverse(), b.cmp(&a));
        prop_assert!(a <= b || b <= a);
    }

    #[test]
    fn prop_order_transitive(a in version_strategy(), b in version_strategy(), c in version_strategy()) {
        if a <= b && b <= c {
            prop_assert!(a <= c);
        }
    }

    #[test]
    fn prop_downgrade_matches_order(cur in version_strategy(), next in version_strategy()) {
        prop_assert_eq!(is_downgrade(&cur, &next), next < cur);
    }
}

#[test]
fn regress_build_metadata_is_ignored() {
    let a = Version::parse("4.2+build1").unwrap();
    let b = Version::parse("4.2.0").unwrap();
    assert_eq!(a, b);
    assert!(!is_downgrade(&Version::parse("4.1.0").unwrap(), &a));
    assert_eq!(a.to_string(), "4.2.0+build1");
}

#[test]
fn regress_prerelease_order() {
    let rc1 = Version::parse("4.1.0-rc1").unwrap();
    let rc2 = Version::parse("4.1.0-rc2").unwrap();
    let rel = Version::parse("4.1.0").unwrap();
    assert!(rc1 < rc2);
    assert!(rc2 < rel);
    assert!(is_downgrade(&rc2, &rc1));
    assert!(is_downgrade(&rel, &rc2));
}

#[test]
fn regress_garbage_is_error() {
    assert!(matches!(Version::parse(""), Err(VersionError::Empty)));
    assert!(matches!(Version::parse("v4.1.0"), Err(VersionError::BadNumber(_))));
    assert!(matches!(Version::parse("1.2.3.4"), Err(VersionError::TooManyComponents)));
    assert!(matches!(Version::parse("4.0.0-rc01"), Err(VersionError::BadPrerelease(_))));
}

#[test]
fn regress_missing_components_are_zero() {
    let v = Version::parse("4.1").unwrap();
    assert_eq!(v, Version::parse("4.1.0").unwrap());
    assert_eq!(v.to_string(), "4.1.0");
}
```

- [x] **Step 3: Создать `native/kernel/src/update/path.rs`**

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeRelPath {
    segments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    Empty,
    EmptySegment,
    Absolute,
    Traversal,
    IllegalChar(char),
    ReservedName(String),
    TrailingDotOrSpace,
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PathError::Empty => write!(f, "пустой путь"),
            PathError::EmptySegment => write!(f, "пустой сегмент пути"),
            PathError::Absolute => write!(f, "абсолютный путь запрещён"),
            PathError::Traversal => write!(f, "сегмент . или .. запрещён"),
            PathError::IllegalChar(c) => write!(f, "недопустимый символ пути: {c:?}"),
            PathError::ReservedName(s) => write!(f, "зарезервированное имя Windows: {s}"),
            PathError::TrailingDotOrSpace => write!(f, "сегмент оканчивается точкой или пробелом"),
        }
    }
}

impl std::error::Error for PathError {}

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn reserved_name(seg: &str) -> bool {
    let base = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
    RESERVED.contains(&base.as_str())
}

impl SafeRelPath {
    pub fn parse(rel: &str) -> Result<Self, PathError> {
        if rel.is_empty() {
            return Err(PathError::Empty);
        }
        if rel.starts_with('/') || rel.starts_with('\\') {
            return Err(PathError::Absolute);
        }
        let mut segments = Vec::new();
        for seg in rel.split(['/', '\\']) {
            if seg.is_empty() {
                return Err(PathError::EmptySegment);
            }
            if seg == "." || seg == ".." {
                return Err(PathError::Traversal);
            }
            if seg.ends_with('.') || seg.ends_with(' ') {
                return Err(PathError::TrailingDotOrSpace);
            }
            if reserved_name(seg) {
                return Err(PathError::ReservedName(seg.to_string()));
            }
            for c in seg.chars() {
                if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                    return Err(PathError::IllegalChar(c));
                }
            }
            segments.push(seg.to_string());
        }
        if segments.is_empty() {
            return Err(PathError::Empty);
        }
        Ok(Self { segments })
    }

    pub fn segments(&self) -> &[String] {
        &self.segments
    }
}
```

- [x] **Step 4: Создать `native/kernel/src/update/path_props.rs`**

```rust
use proptest::prelude::*;

use super::path::{PathError, SafeRelPath};

proptest! {
    #[test]
    fn prop_parse_never_panics(s in any::<String>()) {
        let _ = SafeRelPath::parse(&s);
    }

    #[test]
    fn prop_invariants_on_valid(
        segs in proptest::collection::vec("[a-zA-Z0-9_ -]{1,12}", 1..4)
    ) {
        let rel = segs.join("/");
        if let Ok(p) = SafeRelPath::parse(&rel) {
            prop_assert!(!p.segments().is_empty());
            for s in p.segments() {
                prop_assert!(!s.is_empty());
                prop_assert!(s != "." && s != "..");
                prop_assert!(!s.ends_with('.') && !s.ends_with(' '));
                prop_assert!(!s.contains('/') && !s.contains('\\'));
            }
        }
    }
}

#[test]
fn regress_rejects_windows_traps() {
    for bad in [
        "../secret.txt",
        "C:/secret.txt",
        "C:foo",
        "bin/./cc.exe",
        "bin\\..\\cc.exe",
        "file.exe:hidden",
        "app.dll:$DATA",
        "CON",
        "nul.txt",
        "COM1.log",
        "bin/app.exe.",
        "dir /file",
        "a\u{0001}b",
        "a<b",
        "a|b",
        "",
        "bin//cc.exe",
        "bin/",
        "\\\\server\\share",
    ] {
        assert!(SafeRelPath::parse(bad).is_err(), "должен быть отклонён: {bad:?}");
    }
}

#[test]
fn regress_accepts_normal_paths() {
    let p = SafeRelPath::parse("bin/cc-dbui.exe").unwrap();
    assert_eq!(p.segments(), &["bin".to_string(), "cc-dbui.exe".to_string()]);
    let p2 = SafeRelPath::parse("extensions/папка/файл.txt").unwrap();
    assert_eq!(p2.segments().len(), 3);
}

#[test]
fn regress_error_variants() {
    assert_eq!(SafeRelPath::parse(""), Err(PathError::Empty));
    assert_eq!(SafeRelPath::parse("/x"), Err(PathError::Absolute));
    assert_eq!(SafeRelPath::parse("a/../b"), Err(PathError::Traversal));
    assert_eq!(SafeRelPath::parse("a/b."), Err(PathError::TrailingDotOrSpace));
    assert_eq!(SafeRelPath::parse("a/b:c"), Err(PathError::IllegalChar(':')));
    assert_eq!(SafeRelPath::parse("CON.txt"), Err(PathError::ReservedName("CON.txt".into())));
}
```
Примечание: `"dir /file"` даёт сегмент `"dir "` с хвостовым пробелом, поэтому отклоняется; `"C:foo"` — символ `:`; `"a<b"` — `<`. Все они проходят через один из вариантов ошибки, не требуя отдельной ветки.

- [x] **Step 5: Создать `native/kernel/src/update/url.rs`**

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlError {
    EmptyRel,
    AbsoluteRel,
    UnsupportedScheme,
    Unc,
    HttpDowngrade,
}

impl std::fmt::Display for UrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UrlError::EmptyRel => write!(f, "пустая ссылка"),
            UrlError::AbsoluteRel => write!(f, "абсолютный путь в относительной ссылке"),
            UrlError::UnsupportedScheme => write!(f, "неподдерживаемая схема ссылки"),
            UrlError::Unc => write!(f, "UNC-путь запрещён"),
            UrlError::HttpDowngrade => write!(f, "запрещён переход https -> http"),
        }
    }
}

impl std::error::Error for UrlError {}

fn is_http(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

fn is_absolute_rel(rel: &str) -> bool {
    rel.starts_with('/')
        || rel.starts_with('\\')
        || matches!(
            (rel.as_bytes().first(), rel.as_bytes().get(1)),
            (Some(a), Some(b':')) if a.is_ascii_alphabetic()
        )
}

fn has_scheme(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for c in chars {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.') {
            return false;
        }
    }
    false
}

pub fn join_source(base: &str, rel: &str) -> Result<String, UrlError> {
    let b = base.trim();
    let r = rel.trim();
    if r.is_empty() {
        return Err(UrlError::EmptyRel);
    }
    if is_absolute_rel(r) {
        return Err(UrlError::AbsoluteRel);
    }
    if b.ends_with(".json") {
        if let Some(pos) = b.rfind(['/', '\\']) {
            return Ok(format!("{}/{}", &b[..pos], r.trim_start_matches(['/', '\\'])));
        }
    }
    if is_http(b) {
        return Ok(format!("{}/{}", b.trim_end_matches('/'), r.trim_start_matches('/')));
    }
    let sep = if b.contains('\\') && !b.contains('/') { '\\' } else { '/' };
    Ok(format!("{}{}{}", b.trim_end_matches(['/', '\\']), sep, r))
}

pub fn resolve_item_url(base: &str, url: &str) -> Result<String, UrlError> {
    let u = url.trim();
    if u.is_empty() {
        return Err(UrlError::EmptyRel);
    }
    if u.starts_with("\\\\") || u.starts_with("//") {
        return Err(UrlError::Unc);
    }
    if is_http(u) {
        if base.trim().starts_with("https://") && u.starts_with("http://") {
            return Err(UrlError::HttpDowngrade);
        }
        return Ok(u.to_string());
    }
    if has_scheme(u) {
        return Err(UrlError::UnsupportedScheme);
    }
    join_source(base, u)
}
```

- [x] **Step 6: Создать `native/kernel/src/update/url_props.rs`**

```rust
use super::url::{join_source, resolve_item_url, UrlError};

#[test]
fn regress_url_policy() {
    assert_eq!(
        join_source("https://ex.com/upd/manifest.json", "app.exe").unwrap(),
        "https://ex.com/upd/app.exe"
    );
    assert_eq!(
        resolve_item_url("https://ex.com/upd/manifest.json", "app.exe").unwrap(),
        "https://ex.com/upd/app.exe"
    );
    assert_eq!(
        resolve_item_url("https://ex.com/upd/manifest.json", "http://ex.com/app.exe"),
        Err(UrlError::HttpDowngrade)
    );
    assert_eq!(
        resolve_item_url("https://ex.com/upd/manifest.json", "file:///c:/x.exe"),
        Err(UrlError::UnsupportedScheme)
    );
    assert_eq!(
        resolve_item_url("https://ex.com/upd/manifest.json", "\\\\evil\\share\\x.exe"),
        Err(UrlError::Unc)
    );
    assert_eq!(
        join_source("https://ex.com/upd/manifest.json", "/app.exe"),
        Err(UrlError::AbsoluteRel)
    );
    assert_eq!(
        join_source("C:\\CashControl", "app.exe").unwrap(),
        "C:\\CashControl\\app.exe"
    );
}
```

- [x] **Step 7: Создать `native/kernel/src/update/path_kani.rs`**

```rust
#![allow(clippy::indexing_slicing)]

use super::path::SafeRelPath;

#[kani::proof]
fn proof_safe_rel_path_invariants() {
    const MAX: usize = 16;
    let buf: [u8; MAX] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= MAX);
    if let Ok(s) = core::str::from_utf8(&buf[..len]) {
        if let Ok(p) = SafeRelPath::parse(s) {
            assert!(!p.segments().is_empty());
            for seg in p.segments() {
                assert!(!seg.is_empty());
                assert!(seg != "." && seg != "..");
                assert!(!seg.ends_with('.') && !seg.ends_with(' '));
            }
        }
    }
}
```

- [x] **Step 8: Создать `native/kernel/src/update/mod.rs` и подключить**

```rust
mod path;
#[cfg(kani)]
mod path_kani;
#[cfg(test)]
mod path_props;
mod url;
#[cfg(test)]
mod url_props;
mod version;
#[cfg(test)]
mod version_props;

pub use path::{PathError, SafeRelPath};
pub use url::{join_source, resolve_item_url, UrlError};
pub use version::{is_downgrade, Version, VersionError};
```
В `native/kernel/src/lib.rs` добавить `pub mod update;`.

Run:
```powershell
cargo +stable-x86_64-pc-windows-gnu test -p cc-kernel --offline --manifest-path native\Cargo.toml
```
Expected: PASS.

- [x] **Step 9: Перевести `updater.rs` на ядро**

В `tauri-ui/src-tauri/Cargo.toml` добавить в `[dependencies]`:
```toml
cc-kernel = { path = "../../native/kernel" }
```
В `tauri-ui/src-tauri/src/updater.rs`:
1. Заменить `parse_version` и `version_is_downgrade` на:
```rust
use cc_kernel::update::{is_downgrade, join_source as kernel_join_source, resolve_item_url as kernel_resolve_item_url, SafeRelPath, Version};

fn version_is_downgrade(manifest_version: &str) -> bool {
    let cur = match Version::parse(env!("CARGO_PKG_VERSION")) {
        Ok(v) => v,
        Err(_) => return true,
    };
    match Version::parse(manifest_version) {
        Ok(next) => is_downgrade(&cur, &next),
        Err(_) => true,
    }
}

pub fn join_source(base: &str, rel: &str) -> String {
    kernel_join_source(base, rel).unwrap_or_default()
}

fn resolve_item_url(base: &str, url: &str) -> String {
    kernel_resolve_item_url(base, url).unwrap_or_default()
}
```
Примечание: `join_source`/`resolve_item_url` возвращают пустую строку на ошибке; это приведёт к ошибке загрузки в `fetch_bytes`/`fetch` с понятным сообщением. Если нужен точный текст ошибки, заменить вызовы на `?` с `Result<String, String>`; в этой задаче допустима обёртка `unwrap_or_default` при условии, что тесты на политику URL проходят.
2. Заменить `safe_join_under` на:
```rust
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        (meta.file_attributes() & 0x0400) != 0 || meta.file_type().is_symlink()
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn safe_join_under(root: &Path, rel: &str) -> Result<std::path::PathBuf, String> {
    let parsed = SafeRelPath::parse(rel).map_err(|e| format!("{e}: {rel}"))?;
    match std::fs::symlink_metadata(root) {
        Ok(meta) if is_reparse_point(&meta) => {
            return Err(format!("корневой путь является reparse point: {}", root.display()));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("не удалось проверить корень {}: {e}", root.display())),
    }
    let mut out = root.to_path_buf();
    for seg in parsed.segments() {
        out.push(seg);
        match std::fs::symlink_metadata(&out) {
            Ok(meta) if is_reparse_point(&meta) => {
                return Err(format!("путь содержит символическую ссылку/reparse point: {rel}"));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("не удалось проверить {}: {e}", out.display())),
        }
    }
    Ok(out)
}
```
3. Обновить существующие тесты в `updater.rs`: `safe_join_rejects_escape_and_empty` остаётся; `version_downgrade_detected` остаётся (для текущей версии 4.0.2: `3.9.9` true, текущая false, `5.0.0` false, `4.0.0-rc1` true); добавить:
```rust
#[test]
fn regress_safe_join_rejects_ads_and_reserved() {
    let root = Path::new("C:/app");
    assert!(safe_join_under(root, "bin/cc.exe:hidden").is_err());
    assert!(safe_join_under(root, "CON").is_err());
    assert!(safe_join_under(root, "bin/app.exe.").is_err());
}

#[test]
fn regress_version_metadata_and_prerelease() {
    assert!(!version_is_downgrade("4.0.2+build1"));
    assert!(version_is_downgrade("4.0.2-rc2"));
}
```
Примечание: если `env!("CARGO_PKG_VERSION")` изменится, тест `regress_version_metadata_and_prerelease` привязать к текущей версии через `format!("{}+build1", env!("CARGO_PKG_VERSION"))` и версию с тем же ядром и суффиксом `-rc2`; в этой задаче версия 4.0.2.

Run:
```powershell
cargo +stable-x86_64-pc-windows-gnu test -p cc-kernel -p cc-db --offline --manifest-path native\Cargo.toml
cargo +stable-x86_64-pc-windows-gnu test --offline --manifest-path tauri-ui\src-tauri\Cargo.toml updater::tests
```
Expected: PASS (если сборка tauri долгая, допускается `cargo check` + юнит-тесты `updater::tests`).

- [x] **Step 10: Commit**

```bash
git add native/kernel/src/lib.rs native/kernel/src/update native/Cargo.lock tauri-ui/src-tauri/Cargo.toml tauri-ui/src-tauri/Cargo.lock tauri-ui/src-tauri/src/updater.rs
git commit -m "feat(kernel): Version/SafeRelPath/URL-политика и адаптер updater"
```

---

### Task 3: `scp` — заголовки, кавычки, команды

**Files:**
- Create: `native/kernel/src/scp/mod.rs`
- Create: `native/kernel/src/scp/scp_props.rs`
- Create: `native/kernel/src/scp/scp_kani.rs`
- Modify: `native/kernel/src/lib.rs` (`pub mod scp;`)
- Modify: `native/ssh/Cargo.toml` (`cc-kernel = { path = "../kernel" }`)
- Modify: `native/ssh/src/scp.rs`

**Interfaces:**
- Produces:
  - `cc_kernel::scp::{ScpError, ScpHeader, ScpWire}`
  - `ScpHeader::parse(&str) -> Result<ScpHeader, ScpError>`
  - `ScpWire::quote(&str) -> Result<String, ScpError>`, `sink_command(&str, bool) -> Result<String, ScpError>`, `source_command(&str, bool) -> Result<String, ScpError>`, `put_command(u32, u64, &str) -> Result<String, ScpError>`, `times_command(i64, i64) -> String`, `ack_meaning(u8) -> Option<String>`
- Consumes: `cc-kernel` каркас.

- [x] **Step 1: Создать `native/kernel/src/scp/mod.rs`**

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScpHeader {
    pub mode: u32,
    pub size: u64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScpError {
    EmptyName,
    Traversal,
    IllegalChar(char),
    BadMode,
    BadSize,
    Nul,
    Newline,
    InvalidHeader,
}

impl std::fmt::Display for ScpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScpError::EmptyName => write!(f, "пустое имя файла"),
            ScpError::Traversal => write!(f, "недопустимое имя (traversal)"),
            ScpError::IllegalChar(c) => write!(f, "недопустимый символ: {c:?}"),
            ScpError::BadMode => write!(f, "некорректный режим"),
            ScpError::BadSize => write!(f, "некорректный размер"),
            ScpError::Nul => write!(f, "NUL-байт запрещён"),
            ScpError::Newline => write!(f, "перевод строки запрещён"),
            ScpError::InvalidHeader => write!(f, "некорректный SCP-заголовок"),
        }
    }
}

impl std::error::Error for ScpError {}

fn valid_name(name: &str) -> Result<(), ScpError> {
    if name.is_empty() {
        return Err(ScpError::EmptyName);
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(ScpError::Traversal);
    }
    for c in name.chars() {
        if c == '\0' {
            return Err(ScpError::Nul);
        }
        if c == '\n' || c == '\r' {
            return Err(ScpError::Newline);
        }
        if c.is_control() || !c.is_ascii() {
            return Err(ScpError::IllegalChar(c));
        }
    }
    Ok(())
}

impl ScpHeader {
    pub fn parse(line: &str) -> Result<ScpHeader, ScpError> {
        if line.contains('\0') {
            return Err(ScpError::Nul);
        }
        if line.contains('\n') || line.contains('\r') {
            return Err(ScpError::Newline);
        }
        let rest = line.strip_prefix('C').ok_or(ScpError::InvalidHeader)?;
        let mut parts = rest.splitn(3, ' ');
        let mode_s = parts.next().ok_or(ScpError::InvalidHeader)?;
        let size_s = parts.next().ok_or(ScpError::InvalidHeader)?;
        let name = parts.next().ok_or(ScpError::InvalidHeader)?.to_string();
        if mode_s.is_empty() || mode_s.len() > 4 || !mode_s.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return Err(ScpError::BadMode);
        }
        let mode = u32::from_str_radix(mode_s, 8).map_err(|_| ScpError::BadMode)?;
        if mode == 0 || mode > 0o7777 {
            return Err(ScpError::BadMode);
        }
        if size_s.is_empty() || !size_s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ScpError::BadSize);
        }
        let size = size_s.parse::<u64>().map_err(|_| ScpError::BadSize)?;
        valid_name(&name)?;
        Ok(ScpHeader { mode, size, name })
    }
}

pub struct ScpWire;

impl ScpWire {
    pub fn quote(path: &str) -> Result<String, ScpError> {
        for c in path.chars() {
            if c == '\0' {
                return Err(ScpError::Nul);
            }
            if c == '\n' || c == '\r' {
                return Err(ScpError::Newline);
            }
            if c.is_control() {
                return Err(ScpError::IllegalChar(c));
            }
        }
        let safe = path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
        if path.is_empty() {
            return Ok("''".into());
        }
        if safe {
            return Ok(path.to_string());
        }
        Ok(format!("'{}'", path.replace('\'', r"'\''")))
    }

    fn command(remote: &str, flag: &str, preserve: bool) -> Result<String, ScpError> {
        let raw = if remote.starts_with('-') { format!("./{remote}") } else { remote.to_string() };
        let p = Self::quote(&raw)?;
        if preserve {
            Ok(format!("scp -p {flag} {p}"))
        } else {
            Ok(format!("scp {flag} {p}"))
        }
    }

    pub fn sink_command(remote: &str, preserve: bool) -> Result<String, ScpError> {
        Self::command(remote, "-t", preserve)
    }

    pub fn source_command(remote: &str, preserve: bool) -> Result<String, ScpError> {
        Self::command(remote, "-f", preserve)
    }

    pub fn times_command(mtime: i64, atime: i64) -> String {
        format!("T{mtime} 0 {atime} 0")
    }

    pub fn put_command(mode: u32, size: u64, name: &str) -> Result<String, ScpError> {
        if mode == 0 || mode > 0o7777 {
            return Err(ScpError::BadMode);
        }
        valid_name(name)?;
        Ok(format!("C{mode:04o} {size} {name}"))
    }

    pub fn ack_meaning(byte: u8) -> Option<String> {
        match byte {
            0x00 => None,
            0x01 => Some("warning".into()),
            _ => Some("fatal".into()),
        }
    }
}

#[cfg(test)]
mod scp_props;
#[cfg(kani)]
mod scp_kani;
```

- [x] **Step 2: Создать `native/kernel/src/scp/scp_props.rs`**

```rust
use proptest::prelude::*;

use super::{ScpError, ScpHeader, ScpWire};

fn unquote_posix_single(s: &str) -> Result<String, &'static str> {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while let Some(&ch) = b.get(i) {
        if ch == b'\'' {
            i += 1;
            while let Some(&c) = b.get(i) {
                if c == b'\'' {
                    break;
                }
                out.push(c);
                i += 1;
            }
            if i >= b.len() {
                return Err("unterminated");
            }
            i += 1;
        } else {
            out.push(ch);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "not utf8")
}

proptest! {
    #[test]
    fn prop_parse_never_panics(s in any::<String>()) {
        let _ = ScpHeader::parse(&s);
    }

    #[test]
    fn prop_quote_roundtrip(s in any::<String>()) {
        prop_assume!(!s.chars().any(|c| c.is_control()));
        let q = ScpWire::quote(&s).unwrap();
        prop_assert_eq!(unquote_posix_single(&q).unwrap(), s);
    }

    #[test]
    fn prop_header_roundtrip(
        mode in 1u32..=0o7777,
        size in any::<u64>(),
        name in "[a-zA-Z0-9_.-]{1,20}",
    ) {
        prop_assume!(name != "." && name != "..");
        let line = format!("C{mode:04o} {size} {name}");
        let h = ScpHeader::parse(&line).unwrap();
        prop_assert_eq!(h.mode, mode);
        prop_assert_eq!(h.size, size);
        prop_assert_eq!(h.name, name);
        prop_assert_eq!(ScpWire::put_command(mode, size, &name).unwrap(), line);
    }
}

#[test]
fn regress_quote_rejects_nul_and_newline() {
    assert_eq!(ScpWire::quote("a\0b"), Err(ScpError::Nul));
    assert_eq!(ScpWire::quote("a\nb"), Err(ScpError::Newline));
    assert_eq!(ScpWire::quote(""), Ok("''".into()));
    assert_eq!(ScpWire::quote("a'b"), Ok("'a'\\''b'".into()));
}

#[test]
fn regress_leading_dash_is_neutralized() {
    let cmd = ScpWire::sink_command("-rf", false).unwrap();
    assert_eq!(cmd, "scp -t ./-rf");
    let cmd2 = ScpWire::source_command("-f /tmp/x", false).unwrap();
    assert_eq!(cmd2, "scp -f './-f /tmp/x'");
}

#[test]
fn regress_header_rejects_traversal_and_controls() {
    for bad in [
        "C0644 1 ../evil",
        "C0644 1 /etc/passwd",
        "C0644 1 sub\\evil",
        "C0644 1 file\nC0644 99 evil",
        "C0644 1 file\0x",
        "C0644 1 имя",
        "C0644 1 ",
        "C0644 1 .",
        "C0644 1 ..",
        "+644 1 file",
        "C0644 +1 file",
        "C0000 1 file",
    ] {
        assert!(ScpHeader::parse(bad).is_err(), "должен быть отклонён: {bad:?}");
    }
}

#[test]
fn regress_put_command_validation() {
    assert!(ScpWire::put_command(0o644, 1, "a\nb").is_err());
    assert!(ScpWire::put_command(0o644, 1, "").is_err());
    assert!(ScpWire::put_command(0, 1, "a").is_err());
    assert_eq!(ScpWire::put_command(0o644, 5, "a.bin").unwrap(), "C0644 5 a.bin");
}
```

- [x] **Step 3: Создать `native/kernel/src/scp/scp_kani.rs`**

```rust
#![allow(clippy::indexing_slicing)]

use super::ScpWire;

#[kani::proof]
fn proof_quote_roundtrip_and_safe() {
    const MAX: usize = 12;
    let buf: [u8; MAX] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= MAX);
    if let Ok(s) = core::str::from_utf8(&buf[..len]) {
        if s.bytes().all(|b| b.is_ascii() && b >= 0x20 && b != 0x7f && b != b'\n' && b != b'\r') {
            let q = ScpWire::quote(s).unwrap();
            assert!(!q.is_empty());
            let mut i = 0;
            let qb = q.as_bytes();
            while i < qb.len() {
                if qb[i] == b'\'' {
                    i += 1;
                    while i < qb.len() && qb[i] != b'\'' {
                        assert!(qb[i] != 0 && qb[i] != b'\n' && qb[i] != b'\r');
                        i += 1;
                    }
                    assert!(i < qb.len());
                    i += 1;
                } else {
                    assert!(qb[i] != 0 && qb[i] != b'\n' && qb[i] != b'\r');
                    i += 1;
                }
            }
        }
    }
}
```

- [x] **Step 4: Подключить модуль и прогнать тесты**

В `native/kernel/src/lib.rs` добавить `pub mod scp;`.
Run:
```powershell
cargo +stable-x86_64-pc-windows-gnu test -p cc-kernel --offline --manifest-path native\Cargo.toml
```
Expected: PASS.

- [x] **Step 5: Перевести `cc-ssh::scp` на ядро**

В `native/ssh/Cargo.toml` добавить `cc-kernel = { path = "../kernel" }`.
В `native/ssh/src/scp.rs`:
1. Удалить локальные `ScpHeader`/`ScpWire` (строки ~11-93) и добавить:
```rust
pub use cc_kernel::scp::{ScpError, ScpHeader, ScpWire};
```
2. У вызовов `sink_command`/`source_command` добавить обработку `Result`:
```rust
let sink_cmd = ScpWire::sink_command(remote, preserve)
    .map_err(|e| SshError::Transport(format!("scp: {e}")))?;
let mut channel = self.open_channel(&sink_cmd).await?;

let source_cmd = ScpWire::source_command(remote, preserve)
    .map_err(|e| SshError::Transport(format!("scp: {e}")))?;
let mut channel = self.open_channel(&source_cmd).await?;
```
3. `put_command`:
```rust
let cmd = format!(
    "{}\n",
    ScpWire::put_command(mode, size, &name)
        .map_err(|e| SshError::Transport(format!("scp: {e}")))?
);
```
4. Разбор заголовка заменить `if let Some(h) = ScpHeader::parse(line)` на `if let Ok(h) = ScpHeader::parse(line)`.
5. Удалить/обновить старый тест `rejects_traversal_names` в `scp.rs`: заменить на
```rust
#[test]
fn rejects_traversal_names() {
    assert!(ScpHeader::parse("C0644 1 ../evil").is_err());
    assert!(ScpHeader::parse("C0644 1 /etc/passwd").is_err());
    assert!(ScpHeader::parse("C0644 1 sub\\evil").is_err());
    let ok = ScpHeader::parse("C0644 1 file.txt").unwrap();
    assert_eq!(ok.name, "file.txt");
}
```

Run:
```powershell
cargo +stable-x86_64-pc-windows-gnu test -p cc-ssh --offline --manifest-path native\Cargo.toml --lib
```
Expected: PASS (live-тесты SSH не запускать без `CC4_SSH_*`).

- [x] **Step 6: Commit**

```bash
git add native/kernel/src/lib.rs native/kernel/src/scp native/ssh/Cargo.toml native/ssh/src/scp.rs native/Cargo.lock
git commit -m "feat(kernel): SCP-заголовки, кавычки и команды; адаптер cc-ssh"
```

---

### Task 4: `vnc` — атомарное применение патчей

**Files:**
- Create: `native/kernel/src/vnc/mod.rs`
- Create: `native/kernel/src/vnc/vnc_props.rs`
- Modify: `native/kernel/src/lib.rs` (`pub mod vnc;`)
- Modify: `native/core/Cargo.toml` (`cc-kernel = { path = "../kernel" }`)
- Modify: `native/core/src/vnc/mod.rs` (убрать локальный `RectPatch`, реэкспортировать из ядра)
- Modify: `tauri-ui/src-tauri/src/vnc_ops.rs`

**Interfaces:**
- Produces:
  - `cc_kernel::vnc::{PatchError, RectPatch, apply_patches}`
  - `RectPatch { x: u16, y: u16, width: u16, height: u16, rgba: Vec<u8> }`
  - `apply_patches(buf: &mut [u8], w: u16, h: u16, patches: &[RectPatch]) -> Result<(), PatchError>`
- Consumes: `cc-kernel` каркас.

- [x] **Step 1: Создать `native/kernel/src/vnc/mod.rs`**

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RectPatch {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchError {
    InvalidFrameBuffer,
    OutOfBounds { patch: usize, x: u16, y: u16, width: u16, height: u16 },
    BadPayload { patch: usize, expected: usize, actual: usize },
    ArithmeticOverflow,
}

impl std::fmt::Display for PatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PatchError::InvalidFrameBuffer => write!(f, "размер буфера кадра не равен w*h*4"),
            PatchError::OutOfBounds { patch, x, y, width, height } => {
                write!(f, "патч {patch} ({x},{y},{width}x{height}) выходит за кадр")
            }
            PatchError::BadPayload { patch, expected, actual } => {
                write!(f, "патч {patch}: ожидалось {expected} байт, пришло {actual}")
            }
            PatchError::ArithmeticOverflow => write!(f, "переполнение при расчёте координат"),
        }
    }
}

impl std::error::Error for PatchError {}

fn validate(buf: &[u8], w: u16, h: u16, patches: &[RectPatch]) -> Result<usize, PatchError> {
    let w_usize = w as usize;
    let h_usize = h as usize;
    let expected = w_usize
        .checked_mul(h_usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(PatchError::ArithmeticOverflow)?;
    if buf.len() != expected {
        return Err(PatchError::InvalidFrameBuffer);
    }
    for (idx, p) in patches.iter().enumerate() {
        let pw = p.width as usize;
        let ph = p.height as usize;
        if pw == 0 || ph == 0 {
            continue;
        }
        let right = (p.x as usize).checked_add(pw).ok_or(PatchError::ArithmeticOverflow)?;
        let bottom = (p.y as usize).checked_add(ph).ok_or(PatchError::ArithmeticOverflow)?;
        if right > w_usize || bottom > h_usize {
            return Err(PatchError::OutOfBounds {
                patch: idx,
                x: p.x,
                y: p.y,
                width: p.width,
                height: p.height,
            });
        }
        let need = pw.checked_mul(ph).and_then(|n| n.checked_mul(4)).ok_or(PatchError::ArithmeticOverflow)?;
        if p.rgba.len() != need {
            return Err(PatchError::BadPayload { patch: idx, expected: need, actual: p.rgba.len() });
        }
    }
    Ok(expected)
}

pub fn apply_patches(buf: &mut [u8], w: u16, h: u16, patches: &[RectPatch]) -> Result<(), PatchError> {
    let frame_len = validate(buf, w, h, patches)?;
    if frame_len == 0 {
        return Ok(());
    }
    let w_usize = w as usize;
    let dst_stride = w_usize * 4;
    for p in patches {
        let pw = p.width as usize;
        let ph = p.height as usize;
        if pw == 0 || ph == 0 {
            continue;
        }
        let src_stride = pw * 4;
        let row_bytes = pw * 4;
        for row in 0..ph {
            let src_start = row * src_stride;
            let dst_start = (p.y as usize + row) * dst_stride + p.x as usize * 4;
            let dst_end = dst_start + row_bytes;
            let src_end = src_start + row_bytes;
            let dst = buf
                .get_mut(dst_start..dst_end)
                .ok_or(PatchError::ArithmeticOverflow)?;
            let src = p
                .rgba
                .get(src_start..src_end)
                .ok_or(PatchError::BadPayload { patch: 0, expected: src_end, actual: p.rgba.len() })?;
            dst.copy_from_slice(src);
        }
    }
    Ok(())
}

#[cfg(test)]
mod vnc_props;
```

- [x] **Step 2: Создать `native/kernel/src/vnc/vnc_props.rs`**

```rust
#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::super::{apply_patches, PatchError, RectPatch};

    fn naive_apply(buf: &[u8], w: u16, patches: &[RectPatch]) -> Vec<u8> {
        let mut out = buf.to_vec();
        let w = w as usize;
        for p in patches {
            let pw = p.width as usize;
            let ph = p.height as usize;
            for dy in 0..ph {
                for dx in 0..pw {
                    let si = (dy * pw + dx) * 4;
                    let di = ((p.y as usize + dy) * w + (p.x as usize + dx)) * 4;
                    out[di..di + 4].copy_from_slice(&p.rgba[si..si + 4]);
                }
            }
        }
        out
    }

    fn px(r: u8, g: u8, b: u8, a: u8) -> Vec<u8> {
        vec![r, g, b, a]
    }

    proptest! {
        #[test]
        fn prop_matches_naive_model(
            w in 1u16..=8,
            h in 1u16..=8,
            seed in any::<u64>(),
            count in 0usize..=4,
        ) {
            let mut buf: Vec<u8> = (0..(w as usize * h as usize * 4)).map(|i| (i as u8).wrapping_mul(7)).collect();
            let mut rng = seed;
            let mut patches = Vec::new();
            for _ in 0..count {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                let x = (rng % w as u64) as u16;
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                let y = (rng % h as u64) as u16;
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                let width = 1 + (rng % (w - x) as u64) as u16;
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                let height = 1 + (rng % (h - y) as u64) as u16;
                let rgba: Vec<u8> = (0..width as usize * height as usize * 4).map(|i| ((i + seed as usize) % 251) as u8).collect();
                patches.push(RectPatch { x, y, width, height, rgba });
            }
            let expected = naive_apply(&buf, w, &patches);
            let mut actual = buf.clone();
            apply_patches(&mut actual, w, h, &patches).unwrap();
            prop_assert_eq!(actual, expected);
        }
    }

    #[test]
    fn regress_extra_py_bug() {
        let base = vec![0u8; 4 * 4 * 4];
        let rgba: Vec<u8> = (0..2 * 2 * 4).map(|i| (i + 1) as u8).collect();
        let p = RectPatch { x: 1, y: 1, width: 2, height: 2, rgba };
        let expected = naive_apply(&base, 4, &[p.clone()]);
        let mut buf = base;
        apply_patches(&mut buf, 4, 4, &[p]).unwrap();
        assert_eq!(buf, expected);
        assert_eq!(&buf[0..4], &[0, 0, 0, 0]);
        assert_eq!(&buf[(1 * 4 + 1) * 4..(1 * 4 + 2) * 4], &[1, 2, 3, 4]);
    }

    #[test]
    fn regress_invalid_batch_is_atomic() {
        let original = vec![7u8; 4 * 4 * 4];
        let good = RectPatch { x: 0, y: 0, width: 1, height: 1, rgba: px(1, 2, 3, 4) };
        let bad = RectPatch { x: 3, y: 3, width: 2, height: 1, rgba: vec![0; 8] };
        let mut buf = original.clone();
        let err = apply_patches(&mut buf, 4, 4, &[good, bad]).unwrap_err();
        assert!(matches!(err, PatchError::OutOfBounds { patch: 1, .. }));
        assert_eq!(buf, original);
    }

    #[test]
    fn regress_bad_payload_is_error() {
        let mut buf = vec![0u8; 2 * 2 * 4];
        let p = RectPatch { x: 0, y: 0, width: 2, height: 2, rgba: vec![0; 4] };
        assert!(matches!(apply_patches(&mut buf, 2, 2, &[p]), Err(PatchError::BadPayload { .. })));
    }

    #[test]
    fn regress_split_patch_metamorphic() {
        let w = 3u16;
        let h = 2u16;
        let base = vec![9u8; w as usize * h as usize * 4];
        let whole = RectPatch {
            x: 1,
            y: 0,
            width: 2,
            height: 2,
            rgba: vec![
                1, 2, 3, 4, 5, 6, 7, 8,
                9, 10, 11, 12, 13, 14, 15, 16,
            ],
        };
        let left = RectPatch { x: 1, y: 0, width: 1, height: 2, rgba: vec![1, 2, 3, 4, 9, 10, 11, 12] };
        let right = RectPatch { x: 2, y: 0, width: 1, height: 2, rgba: vec![5, 6, 7, 8, 13, 14, 15, 16] };
        let mut a = base.clone();
        let mut b = base;
        apply_patches(&mut a, w, h, &[whole]).unwrap();
        apply_patches(&mut b, w, h, &[left, right]).unwrap();
        assert_eq!(a, b);
    }
}
```

- [x] **Step 3: Подключить модуль и прогнать тесты**

В `native/kernel/src/lib.rs` добавить `pub mod vnc;`.
Run:
```powershell
cargo +stable-x86_64-pc-windows-gnu test -p cc-kernel --offline --manifest-path native\Cargo.toml
```
Expected: PASS.

- [x] **Step 4: Перевести `cc-core::vnc` и `vnc_ops` на ядро**

В `native/core/Cargo.toml` добавить `cc-kernel = { path = "../kernel" }`.
В `native/core/src/vnc/mod.rs` удалить локальное определение `RectPatch` и добавить:
```rust
pub use cc_kernel::vnc::RectPatch;
```
В `tauri-ui/src-tauri/Cargo.toml` добавить `cc-kernel = { path = "../../native/kernel" }`.
В `tauri-ui/src-tauri/src/vnc_ops.rs` удалить локальную функцию `apply_patches` (строки 113-158) и заменить её вызов:
```rust
let patches_ok = cc_kernel::vnc::apply_patches(&mut g.rgba, w, h, &patches).is_ok();
if !patches_ok {
    g.full_dirty = true;
    g.pending_patches.clear();
    g.pending_bytes = 0;
}
if !g.full_dirty {
    let screen_bytes = w as usize * h as usize * 4;
    let byte_limit = (screen_bytes / 2).max(4 * 1024 * 1024);
    let patch_bytes: usize = patches.iter().map(|p| p.rgba.len()).sum();
    let count_overflow = g.pending_patches.len() + patches.len() > 64;
    let bytes_overflow = g.pending_bytes + patch_bytes > byte_limit;
    if count_overflow || bytes_overflow {
        g.full_dirty = true;
        g.pending_patches.clear();
        g.pending_bytes = 0;
    } else {
        g.pending_bytes += patch_bytes;
        g.pending_patches.extend(patches);
    }
}
```
Удалить неиспользуемый импорт `RectPatch` в `vnc_ops.rs` (если после удаления локальной функции он больше не используется в файле; `FrameBuffer.pending_patches` всё ещё использует `RectPatch`, поэтому импорт оставить).

Run:
```powershell
cargo +stable-x86_64-pc-windows-gnu test -p cc-core --offline --manifest-path native\Cargo.toml
cargo +stable-x86_64-pc-windows-gnu check --offline --manifest-path tauri-ui\src-tauri\Cargo.toml
```
Expected: PASS/CHECK OK. Если тесты `cc-core` включают live-тесты, гонять только `--lib` и unit-тесты без сети.

- [x] **Step 5: Commit**

```bash
git add native/kernel/src/lib.rs native/kernel/src/vnc native/core/Cargo.toml native/core/src/vnc/mod.rs native/Cargo.lock tauri-ui/src-tauri/Cargo.toml tauri-ui/src-tauri/Cargo.lock tauri-ui/src-tauri/src/vnc_ops.rs
git commit -m "feat(kernel): атомарное применение VNC-патчей; адаптеры cc-core и vnc_ops"
```

---

### Task 5: Контрольная проверка пилота

**Files:**
- Modify: `native/kernel/src/lib.rs` (при необходимости точечные `#[allow]` для Kani)
- Create: `native/kernel/proptest-regressions/` (если proptest сохранил контрпримеры)
- Modify: `docs/backlog.md` (запись о пилоте, если принято в проекте)

**Interfaces:**
- Consumes: все предыдущие задачи.
- Produces: зелёные тесты, clippy, Kani CI-конфигурация, запись о результате.

- [x] **Step 1: Прогнать полный набор локально**

Run:
```powershell
$env:PATH = "D:\Project\CashControl4\tools\w64devkit\w64devkit\bin;$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$env:PATH"
cargo +stable-x86_64-pc-windows-gnu test -p cc-kernel --offline --manifest-path native\Cargo.toml
cargo +stable-x86_64-pc-windows-gnu clippy -p cc-kernel --offline --manifest-path native\Cargo.toml -- -D warnings
cargo +stable-x86_64-pc-windows-gnu test -p cc-db --offline --manifest-path native\Cargo.toml --lib
cargo +stable-x86_64-pc-windows-gnu test -p cc-ssh --offline --manifest-path native\Cargo.toml --lib
cargo +stable-x86_64-pc-windows-gnu test -p cc-core --offline --manifest-path native\Cargo.toml --lib
cargo +stable-x86_64-pc-windows-gnu test --offline --manifest-path tauri-ui\src-tauri\Cargo.toml updater::tests
```
Expected: PASS. Живые тесты БД/SSH без переменных `CC4_DB_PASS_FILE`/`CC4_SSH_*` не запускать.

- [x] **Step 2: Проверить `proptest-regressions` и повторяемость**

Если появились файлы `native/kernel/**/proptest-regressions/*.txt`, убедиться, что они добавлены в git. Повторный прогон тестов должен быть зелёным и детерминированным.

- [x] **Step 3: Проверить Kani локально или в CI**

Если WSL недоступен, запушить ветку и дождаться job `kani` в GitHub Actions. Ожидаемый результат: `cargo-kani -p cc-kernel` проходит; harness'ы `proof_decode_numeric_no_panic`, `proof_safe_rel_path_invariants`, `proof_quote_roundtrip_and_safe` не отключают unwinding assertions и укладываются в 5 минут. Если Kani находит контрпример, исправить реализацию или сузить домен только через `kani::assume` с обоснованием и подтверждением человека.

- [x] **Step 4: (Опционально, одноразово) Мутационная проверка**

Если `cargo-mutants` установлен, выполнить:
```powershell
cargo mutants -p cc-kernel --manifest-path native\Cargo.toml --in-place=false
```
Ожидание: выжившие мутанты в проверяемой логике отсутствуют; иначе добавить свойства/регресс-тесты.

- [x] **Step 5: Запись в `docs/backlog.md` (если файл не имеет чужих незакоммиченных правок)**

Если `docs/backlog.md` чистый (`git status --short docs/backlog.md` пуст), добавить в конец раздела об изменениях (в формате существующих записей) краткую строку:
```markdown
### 2026-12-22 — Чистое ядро cc-kernel: пилот
- Выделен `native/kernel` без тяжёлых зависимостей; `pg`, `update`, `scp`, `vnc` переведены на ядро с контрактами, proptest и Kani-harness'ами.
- `cc-db::decode` больше не использует `catch_unwind` и не паникует на коротких буферах; `parse_version` заменён на SemVer-`Version`; `safe_join_under` валидирует пути по правилам Windows в ядре; SCP-команды обезвреживают ведущий `-`; VNC-патчи применяются атомарно.
```
Если файл уже изменён пользователем, запись не добавлять и коммитить только `native/kernel`; отметить в отчёте, что запись в backlog отложена.

- [x] **Step 6: Commit**

```bash
git add native/kernel
git commit -m "test(kernel): контрольная проверка пилота cc-kernel"
```
Если Step 5 выполнялся и `docs/backlog.md` был чистым, добавить `docs/backlog.md` в `git add`.
