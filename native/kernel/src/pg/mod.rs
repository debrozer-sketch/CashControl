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

/// Ошибка bounds-checked чтения wire-примитивов.
///
/// # Contracts
/// - Requires: нет, значение формируется только функциями [`wire`].
/// - Ensures: `TooShort` хранит требуемый и фактический размер в байтах;
///   `Invalid` хранит статическое описание нарушения.
/// - Errors: не применимо (это тип ошибки).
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
