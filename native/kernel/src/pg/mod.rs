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

#[cfg(test)]
mod tests {
    use super::{NumericError, WireError};

    #[test]
    fn regress_error_display_texts() {
        assert_eq!(
            WireError::TooShort { expected: 2, got: 1 }.to_string(),
            "слишком короткий буфер: нужно 2, есть 1"
        );
        assert_eq!(
            WireError::Invalid("numeric").to_string(),
            "некорректные данные: numeric"
        );
        assert_eq!(NumericError::TooShort.to_string(), "numeric: буфер короче 8 байт");
        assert_eq!(
            NumericError::InvalidLength.to_string(),
            "numeric: длина не соответствует ndigits"
        );
        assert_eq!(
            NumericError::InvalidSign(0x1234).to_string(),
            "numeric: неизвестный sign 0x1234"
        );
        assert_eq!(
            NumericError::InvalidDigit { index: 2, value: 10000 }.to_string(),
            "numeric: разряд 2 вне 0..=9999: 10000"
        );
        assert_eq!(
            NumericError::NegativeDscale(-1).to_string(),
            "numeric: отрицательный dscale -1"
        );
        assert_eq!(
            NumericError::OutputTooLarge { estimated: 70000 }.to_string(),
            "numeric: результат слишком большой (70000 байт)"
        );
    }
}
