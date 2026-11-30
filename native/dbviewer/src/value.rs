//! Значения ячеек: реэкспорт общего `cc_db::CellValue` (волна 0).
//! Паритет python-типов, которые отдаёт cashcore:
//! None/bool/int/float/Decimal/str/bytes/dict|list/date/time/datetime.

use crate::format::{hex, py_dumps, py_float};

pub use cc_db::CellValue;

use chrono::{NaiveDateTime, NaiveTime};

/// Хелперы python-паритета поверх внешнего типа (cc_db::CellValue):
/// расширение трейтом, у чужого enum нельзя объявить inherent-impl.
pub trait CellValueExt {
    fn is_null(&self) -> bool;
    /// Текст для сравнения/логики (`str(v)` без форматирования дат).
    fn as_str(&self) -> String;
    fn as_i64(&self) -> Option<i64>;
    fn as_bool(&self) -> Option<bool>;
    /// `_py_to_param`: значение -> строковый параметр моста (None -> NULL).
    /// Строка — универсальная форма для `(($n::text)::type)`.
    fn to_param(&self) -> Option<String>;
}

impl CellValueExt for CellValue {
    fn is_null(&self) -> bool {
        matches!(self, CellValue::Null)
    }

    fn as_str(&self) -> String {
        match self {
            CellValue::Text(s) | CellValue::Decimal(s) => s.clone(),
            other => crate::format::fmt(other),
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            CellValue::Int(i) => Some(*i),
            CellValue::Float(f) => Some(*f as i64),
            CellValue::Decimal(s) | CellValue::Text(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            CellValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn to_param(&self) -> Option<String> {
        Some(match self {
            CellValue::Null => return None,
            CellValue::Bool(b) => (if *b { "true" } else { "false" }).into(),
            CellValue::Int(i) => i.to_string(),
            CellValue::Float(f) => py_float(*f),
            CellValue::Decimal(s) | CellValue::Text(s) => s.clone(),
            CellValue::Bytes(b) => format!("\\x{}", hex(b)),
            // В python здесь был str(dict) — repr с одинарными кавычками,
            // невалидный JSON. В порте уходит настоящий JSON.
            CellValue::Json(v) => py_dumps(v),
            CellValue::Date(d) => d.format("%Y-%m-%d").to_string(),
            CellValue::Time(t) => iso_time(t),
            CellValue::Timestamp(dt) => format!("{}+00:00", iso_datetime(dt)),
        })
    }
}

/// `time.isoformat()`: микросекунды — только если не ноль.
pub fn iso_time(t: &NaiveTime) -> String {
    use chrono::Timelike;
    let us = t.nanosecond() / 1000;
    if us == 0 {
        t.format("%H:%M:%S").to_string()
    } else {
        format!("{}.{:06}", t.format("%H:%M:%S"), us)
    }
}

/// `datetime.isoformat(sep=' ')` / `str(datetime)` без зоны.
pub fn iso_datetime(dt: &NaiveDateTime) -> String {
    use chrono::Timelike;
    let us = dt.nanosecond() / 1000;
    if us == 0 {
        dt.format("%Y-%m-%d %H:%M:%S").to_string()
    } else {
        format!("{}.{:06}", dt.format("%Y-%m-%d %H:%M:%S"), us)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn params() {
        assert_eq!(CellValue::Null.to_param(), None);
        assert_eq!(CellValue::Bool(true).to_param().unwrap(), "true");
        assert_eq!(CellValue::Float(1.0).to_param().unwrap(), "1.0");
        assert_eq!(
            CellValue::Bytes(vec![0xde, 0xad]).to_param().unwrap(),
            "\\xdead"
        );
        let d = NaiveDate::from_ymd_opt(2026, 1, 2).unwrap();
        let t = d.and_hms_micro_opt(3, 4, 5, 0).unwrap();
        assert_eq!(
            CellValue::Timestamp(t).to_param().unwrap(),
            "2026-01-02 03:04:05+00:00"
        );
        let t2 = d.and_hms_micro_opt(3, 4, 5, 120).unwrap();
        assert_eq!(
            CellValue::Timestamp(t2).to_param().unwrap(),
            "2026-01-02 03:04:05.000120+00:00"
        );
    }
}
