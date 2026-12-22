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
        let dot_len = usize::from(frac_len > 0);
        let estimated = 1usize
            .saturating_add(int_len)
            .saturating_add(dot_len)
            .saturating_add(frac_len);
        if estimated > MAX_OUTPUT_BYTES {
            return Err(NumericError::OutputTooLarge { estimated });
        }
        let mut body = String::with_capacity(estimated);
        if self.weight < 0 || self.digits.is_empty() {
            body.push('0');
        } else {
            for i in 0..=self.weight as i32 {
                let d = self.digit(i);
                if i == 0 {
                    let _ = write!(body, "{d}");
                } else {
                    let _ = write!(body, "{d:04}");
                }
            }
        }
        if frac_len > 0 {
            body.push('.');
            let mut i = self.weight as i32 + 1;
            let mut left = frac_len;
            while left > 0 {
                let d = self.digit(i);
                let group = format!("{d:04}");
                let take = left.min(4);
                if let Some(part) = group.get(..take) {
                    body.push_str(part);
                }
                left -= take;
                i += 1;
            }
        }
        let negative = self.sign == Sign::Neg
            && body.chars().any(|c| c != '0' && c != '.');
        let mut s = String::with_capacity(body.len() + usize::from(negative));
        if negative {
            s.push('-');
        }
        s.push_str(&body);
        Ok(s)
    }
}

pub fn decode_numeric(b: &[u8]) -> Result<String, NumericError> {
    NumericView::parse(b)?.format()
}
