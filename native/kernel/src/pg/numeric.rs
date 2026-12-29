use super::wire;

/// Верхний предел оценки размера отформатированного numeric в байтах.
///
/// # Contracts
/// - Requires: константа, предусловий нет.
/// - Ensures: при оценке длины больше этого значения форматирование
///   возвращает [`NumericError::OutputTooLarge`].
/// - Errors: не применимо.
pub const MAX_OUTPUT_BYTES: usize = 65_536;

/// Знак и специальное значение PostgreSQL `numeric`.
///
/// # Contracts
/// - Requires: значения конструируются парсером [`NumericView::parse`].
/// - Ensures: `Pos`/`Neg` — обычные числа, `NaN`, `Infinity`, `NegInfinity` —
///   специальные коды wire-формата.
/// - Errors: не применимо.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    Pos,
    Neg,
    NaN,
    Infinity,
    NegInfinity,
}

/// Ошибка разбора или форматирования PostgreSQL `numeric`.
///
/// # Contracts
/// - Requires: нет, формируется валидатором.
/// - Ensures: вариант кодирует конкретное нарушение wire-формата или лимита
///   вывода.
/// - Errors: не применимо (это тип ошибки).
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

/// Валидированное представление PostgreSQL `numeric` без аллокаций.
///
/// # Contracts
/// - Requires: создаётся только через [`NumericView::parse`]; поля приватные.
/// - Ensures: `digits` содержит `nd` big-endian `u16`-разрядов, каждый
///   в `0..=9999`; `dscale` неотрицателен (для специальных значений 0).
/// - Errors: не применимо.
#[derive(Debug, Clone, Copy)]
pub struct NumericView<'a> {
    sign: Sign,
    weight: i16,
    dscale: u16,
    digits: &'a [u8],
}

impl<'a> NumericView<'a> {
    /// Разбирает и валидирует PostgreSQL `numeric` wire-формат.
    ///
    /// Wire-формат: `ndigits: i16`, `weight: i16`, `sign: u16`,
    /// `dscale: i16`, затем `ndigits` big-endian `u16`-разрядов по основанию
    /// 10000. Реализация требует `b.len() >= 8`; для кодов знаков
    /// `0xC000`/`0xD000`/`0xF000` немедленно возвращает `NaN`/`Infinity`/
    /// `-Infinity` без проверки `ndigits`, длины и `dscale`. Для обычных
    /// знаков (`0x0000` Pos, `0x4000` Neg): `ndigits >= 0`,
    /// `b.len() == 8 + 2 * ndigits`, `dscale >= 0`, каждый разряд `<= 9999`.
    ///
    /// # Contracts
    /// - Requires: произвольный срез `b`.
    /// - Ensures: при `Ok` возвращён `NumericView` с валидированными полями;
    ///   для специальных значений `weight == 0`, `dscale == 0`, `digits` пуст.
    /// - Errors: `TooShort` при `b.len() < 8`; `InvalidSign` при неизвестном
    ///   коде знака; `InvalidLength` при `ndigits < 0` или несовпадении длины;
    ///   `NegativeDscale` при `dscale < 0`; `InvalidDigit` при разряде
    ///   `> 9999`.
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

    /// Форматирует валидированное значение в десятичную строку.
    ///
    /// Специальные значения дают `"NaN"`, `"Infinity"`, `"-Infinity"`.
    /// Обычные: целая часть по группам веса (при `weight < 0` или пустых
    /// разрядах — `"0"`), затем при `dscale > 0` точка и ровно `dscale`
    /// дробных цифр. Знак `-` подавляется, если отображаемая часть состоит
    /// только из нулей и точки (отрицательный ноль печатается как `0`/`0.00`).
    ///
    /// # Contracts
    /// - Requires: `self` получен из [`NumericView::parse`].
    /// - Ensures: при `Ok` строка имеет ровно `dscale` цифр после точки (если
    ///   `dscale > 0`), не содержит `-` для отображаемого нуля и всегда
    ///   непуста; длина не превышает `MAX_OUTPUT_BYTES`.
    /// - Errors: `OutputTooLarge { estimated }`, если оценка длины вывода
    ///   (`1 + целая часть + точка + dscale`) больше `MAX_OUTPUT_BYTES`.
    pub fn format(&self) -> Result<String, NumericError> {
        match self.sign {
            Sign::NaN => return Ok("NaN".into()),
            Sign::Infinity => return Ok("Infinity".into()),
            Sign::NegInfinity => return Ok("-Infinity".into()),
            _ => {}
        }
        let estimated = self.estimated_len();
        if estimated > MAX_OUTPUT_BYTES {
            return Err(NumericError::OutputTooLarge { estimated });
        }
        let mut body = String::with_capacity(estimated);
        let has_nonzero = self.write_body(&mut body)?;
        let negative = self.sign == Sign::Neg && has_nonzero;
        let mut s = String::with_capacity(body.len() + usize::from(negative));
        if negative {
            s.push('-');
        }
        s.push_str(&body);
        Ok(s)
    }

    fn estimated_len(&self) -> usize {
        let int_groups = (self.weight.max(0) as usize) + 1;
        let int_len = if self.weight < 0 {
            1
        } else {
            int_groups.saturating_mul(4)
        };
        let frac_len = self.dscale as usize;
        let dot_len = usize::from(frac_len > 0);
        1usize
            .saturating_add(int_len)
            .saturating_add(dot_len)
            .saturating_add(frac_len)
    }

    /// Записывает тело числа без знака в произвольный приёмник и возвращает
    /// признак наличия ненулевой цифры. Аллокаций нет: это позволяет Kani
    /// проверять форматирование на малых границах без `String`.
    pub(super) fn write_body<S: CharSink>(&self, out: &mut S) -> Result<bool, NumericError> {
        let estimated = self.estimated_len();
        if estimated > MAX_OUTPUT_BYTES {
            return Err(NumericError::OutputTooLarge { estimated });
        }
        let mut has_nonzero = false;
        if self.weight < 0 || self.digits.is_empty() {
            out.push_char('0');
        } else {
            for i in 0..=self.weight as i32 {
                let d = self.digit(i);
                if i == 0 {
                    has_nonzero |= push_unpadded(out, d);
                } else {
                    has_nonzero |= push_four_digits(out, d);
                }
            }
        }
        let frac_len = self.dscale as usize;
        if frac_len > 0 {
            out.push_char('.');
            let mut i = self.weight as i32 + 1;
            let mut left = frac_len;
            while left > 0 {
                let d = self.digit(i);
                let take = left.min(4);
                has_nonzero |= push_digit_prefix(out, d, take);
                left -= take;
                i += 1;
            }
        }
        Ok(has_nonzero)
    }
}

/// Приёмник символов для [`NumericView::write_body`].
pub(super) trait CharSink {
    fn push_char(&mut self, c: char);
}

impl CharSink for String {
    fn push_char(&mut self, c: char) {
        self.push(c);
    }
}

fn four_digits(value: u16) -> [u8; 4] {
    let mut v = value;
    let d3 = (v % 10) as u8;
    v /= 10;
    let d2 = (v % 10) as u8;
    v /= 10;
    let d1 = (v % 10) as u8;
    v /= 10;
    let d0 = (v % 10) as u8;
    [b'0' + d0, b'0' + d1, b'0' + d2, b'0' + d3]
}

fn push_four_digits<S: CharSink>(out: &mut S, value: u16) -> bool {
    let mut nonzero = false;
    for &byte in four_digits(value).iter() {
        if byte != b'0' {
            nonzero = true;
        }
        out.push_char(byte as char);
    }
    nonzero
}

fn push_unpadded<S: CharSink>(out: &mut S, value: u16) -> bool {
    let mut started = false;
    let mut nonzero = false;
    for &byte in four_digits(value).iter() {
        if !started && byte == b'0' {
            continue;
        }
        started = true;
        if byte != b'0' {
            nonzero = true;
        }
        out.push_char(byte as char);
    }
    if !started {
        out.push_char('0');
    }
    nonzero
}

fn push_digit_prefix<S: CharSink>(out: &mut S, value: u16, take: usize) -> bool {
    let mut nonzero = false;
    for &byte in four_digits(value).iter().take(take) {
        if byte != b'0' {
            nonzero = true;
        }
        out.push_char(byte as char);
    }
    nonzero
}

/// Разбирает и форматирует PostgreSQL `numeric` за один вызов.
///
/// # Contracts
/// - Requires: произвольный срез `b`.
/// - Ensures: при `Ok` результат эквивалентен
///   `NumericView::parse(b)?.format()?`.
/// - Errors: все варианты [`NumericError`] из [`NumericView::parse`] и
///   [`NumericView::format`].
pub fn decode_numeric(b: &[u8]) -> Result<String, NumericError> {
    NumericView::parse(b)?.format()
}

#[cfg(test)]
mod tests {
    use super::{NumericView, Sign};

    #[test]
    fn regress_estimated_len_branches() {
        let view = |weight, dscale| NumericView {
            sign: Sign::Pos,
            weight,
            dscale,
            digits: &[],
        };
        assert_eq!(view(0, 0).estimated_len(), 5);
        assert_eq!(view(-1, 0).estimated_len(), 2);
        assert_eq!(view(-1, 2).estimated_len(), 5);
        assert_eq!(view(1, 0).estimated_len(), 9);
        assert_eq!(view(0, 2).estimated_len(), 8);
    }
}
