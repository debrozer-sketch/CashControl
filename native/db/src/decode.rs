//! Бинарное декодирование значений PostgreSQL (волна 0, порт из
//! dbviewer/src/db.rs): так различимы numeric/date/time/timestamp/json/
//! массивы и экзотика (interval/uuid/inet/money/macaddr/timetz).
//!
//! Принцип: значение читается как сырые байты (`Raw`) и декодируется по
//! типу колонки вручную. Любая паника декодера -> текст/байты, запрос
//! не валится (паритет psycopg2: строка всегда приходит в python).

use chrono::{Duration as ChronoDuration, NaiveDate, NaiveTime};
use tokio_postgres::types::{FromSql, Kind as PgKind, Type};
use tokio_postgres::Row;

use crate::session::CellValue;

/// Серверный лимит запроса (workers.py::STATEMENT_TIMEOUT_MS).
pub const STATEMENT_TIMEOUT_MS: u64 = 120_000;
/// Зона сессии (workers.py::SESSION_TIMEZONE).
pub const SESSION_TIMEZONE: &str = "UTC";
pub const CONNECT_TIMEOUT_S: f64 = 5.0;

/// Конверсия ячейки по типу колонки; NULL обязан дойти как Null.
pub fn cell_value(row: &Row, index: usize) -> CellValue {
    let column = &row.columns()[index];
    let raw: Option<Raw> = match row.try_get(index) {
        Ok(r) => r,
        // Значение не влезло в Raw (невозможно: accepts всегда true) —
        // страховка от регрессий tokio-postgres.
        Err(_) => return CellValue::Null,
    };
    match raw {
        None => CellValue::Null,
        Some(Raw(b)) => decode(column.type_(), b),
    }
}

struct Raw<'a>(&'a [u8]);

impl<'a> FromSql<'a> for Raw<'a> {
    fn from_sql(_: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Raw(raw))
    }
    fn accepts(_: &Type) -> bool {
        true
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn be_i16(b: &[u8]) -> i16 {
    i16::from_be_bytes([b[0], b[1]])
}
fn be_i32(b: &[u8]) -> i32 {
    i32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
fn be_i64(b: &[u8]) -> i64 {
    i64::from_be_bytes(b[..8].try_into().unwrap())
}

fn pg_epoch() -> NaiveDate {
    NaiveDate::from_ymd_opt(2000, 1, 1).unwrap()
}

/// numeric (base-10000) -> `str(Decimal)` psycopg2: dscale цифр после
/// точки, даже нулевые хвосты; NaN/Infinity — как текст.
pub fn decode_numeric(b: &[u8]) -> String {
    if b.len() < 8 {
        return String::new();
    }
    let nd = be_i16(&b[0..2]) as i32;
    let weight = be_i16(&b[2..4]) as i32;
    let sign = u16::from_be_bytes([b[4], b[5]]);
    let dscale = be_i16(&b[6..8]).max(0) as usize;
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

fn text_or_bytes(raw: &[u8]) -> CellValue {
    match std::str::from_utf8(raw) {
        Ok(s) => CellValue::Text(s.to_string()),
        Err(_) => CellValue::Bytes(raw.to_vec()),
    }
}

fn to_json(v: CellValue) -> serde_json::Value {
    match v {
        CellValue::Null => serde_json::Value::Null,
        CellValue::Bool(b) => serde_json::Value::Bool(b),
        CellValue::Int(i) => serde_json::Value::from(i),
        CellValue::Float(f) => serde_json::Number::from_f64(f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        CellValue::Decimal(s) => {
            serde_json::from_str::<serde_json::Value>(&s).unwrap_or(serde_json::Value::String(s))
        }
        CellValue::Json(j) => j,
        other => serde_json::Value::String(fmt_str(&other)),
    }
}

fn fmt_str(v: &CellValue) -> String {
    match v {
        CellValue::Text(s) => s.clone(),
        other => format!("{other:?}"),
    }
}

fn interval_text(b: &[u8]) -> String {
    let micros = be_i64(&b[0..8]);
    let days = be_i32(&b[8..12]);
    let months = be_i32(&b[12..16]);
    let mut parts = vec![];
    let (y, m) = (months / 12, months % 12);
    if y != 0 {
        parts.push(format!("{y} year{}", if y.abs() == 1 { "" } else { "s" }));
    }
    if m != 0 {
        parts.push(format!("{m} mon{}", if m.abs() == 1 { "" } else { "s" }));
    }
    if days != 0 {
        parts.push(format!(
            "{days} day{}",
            if days.abs() == 1 { "" } else { "s" }
        ));
    }
    if micros != 0 || parts.is_empty() {
        let neg = micros < 0;
        let a = micros.abs();
        let (h, rem) = (a / 3_600_000_000, a % 3_600_000_000);
        let (mi, rem) = (rem / 60_000_000, rem % 60_000_000);
        let (s, us) = (rem / 1_000_000, rem % 1_000_000);
        let mut t = format!("{}{:02}:{:02}:{:02}", if neg { "-" } else { "" }, h, mi, s);
        if us != 0 {
            t.push_str(format!(".{us:06}").trim_end_matches('0'));
        }
        parts.push(t);
    }
    parts.join(" ")
}

fn decode_array(raw: &[u8]) -> CellValue {
    if raw.len() < 12 {
        return CellValue::Json(serde_json::Value::Array(vec![]));
    }
    let ndim = be_i32(&raw[0..4]) as usize;
    let elem_oid = u32::from_be_bytes(raw[8..12].try_into().unwrap());
    let elem_ty = Type::from_oid(elem_oid);
    let mut pos = 12;
    let mut dims = vec![];
    for _ in 0..ndim {
        dims.push(be_i32(&raw[pos..pos + 4]).max(0) as usize);
        pos += 8;
    }
    fn build(raw: &[u8], pos: &mut usize, dims: &[usize], ty: &Option<Type>) -> serde_json::Value {
        let mut out = Vec::with_capacity(dims[0]);
        for _ in 0..dims[0] {
            if dims.len() > 1 {
                out.push(build(raw, pos, &dims[1..], ty));
            } else {
                let len = be_i32(&raw[*pos..*pos + 4]);
                *pos += 4;
                if len < 0 {
                    out.push(serde_json::Value::Null);
                } else {
                    let l = len as usize;
                    let el = &raw[*pos..*pos + l];
                    *pos += l;
                    out.push(match ty {
                        Some(t) => to_json(decode(t, el)),
                        None => to_json(text_or_bytes(el)),
                    });
                }
            }
        }
        serde_json::Value::Array(out)
    }
    if ndim == 0 {
        return CellValue::Json(serde_json::Value::Array(vec![]));
    }
    CellValue::Json(build(raw, &mut pos, &dims, &elem_ty))
}

/// Бинарное значение -> `CellValue` по типу колонки. Защита от обрезанных
/// данных: любая паника декодера -> текст/байты.
pub fn decode(ty: &Type, raw: &[u8]) -> CellValue {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode_inner(ty, raw)));
    r.unwrap_or_else(|_| text_or_bytes(raw))
}

fn decode_inner(ty: &Type, raw: &[u8]) -> CellValue {
    if let PgKind::Array(_) = ty.kind() {
        return decode_array(raw);
    }
    if let PgKind::Domain(inner) = ty.kind() {
        return decode(inner, raw);
    }
    if let PgKind::Enum(_) = ty.kind() {
        return text_or_bytes(raw);
    }
    match *ty {
        Type::BOOL => CellValue::Bool(raw[0] != 0),
        Type::INT2 => CellValue::Int(be_i16(raw) as i64),
        Type::INT4 => CellValue::Int(be_i32(raw) as i64),
        Type::INT8 => CellValue::Int(be_i64(raw)),
        Type::OID => CellValue::Int(u32::from_be_bytes(raw[..4].try_into().unwrap()) as i64),
        Type::FLOAT4 => {
            let f = f32::from_be_bytes(raw[..4].try_into().unwrap());
            // psycopg2 разбирал текст float4out: кратчайшее десятичное
            CellValue::Float(f.to_string().parse::<f64>().unwrap_or(f as f64))
        }
        Type::FLOAT8 => CellValue::Float(f64::from_be_bytes(raw[..8].try_into().unwrap())),
        Type::NUMERIC => CellValue::Decimal(decode_numeric(raw)),
        Type::MONEY => {
            let c = be_i64(raw);
            CellValue::Text(format!(
                "{}{}.{:02}",
                if c < 0 { "-" } else { "" },
                c.abs() / 100,
                c.abs() % 100
            ))
        }
        Type::BYTEA => CellValue::Bytes(raw.to_vec()),
        Type::JSON => match serde_json::from_slice::<serde_json::Value>(raw) {
            Ok(v) => json_cell(v),
            Err(_) => text_or_bytes(raw),
        },
        Type::JSONB => {
            match serde_json::from_slice::<serde_json::Value>(raw.get(1..).unwrap_or(&[])) {
                Ok(v) => json_cell(v),
                Err(_) => text_or_bytes(raw),
            }
        }
        Type::DATE => {
            let d = be_i32(raw);
            match i32::MAX == d || i32::MIN == d {
                true => CellValue::Text(if d > 0 { "infinity" } else { "-infinity" }.into()),
                false => pg_epoch()
                    .checked_add_signed(ChronoDuration::days(d as i64))
                    .map(CellValue::Date)
                    .unwrap_or_else(|| CellValue::Text(format!("date({d})"))),
            }
        }
        Type::TIME => {
            let us = be_i64(raw);
            NaiveTime::from_num_seconds_from_midnight_opt(
                (us / 1_000_000) as u32,
                ((us % 1_000_000) * 1000) as u32,
            )
            .map(CellValue::Time)
            .unwrap_or(CellValue::Text(us.to_string()))
        }
        Type::TIMETZ => {
            let us = be_i64(&raw[0..8]);
            let zone = be_i32(&raw[8..12]); // секунды к западу от UTC
            let t = NaiveTime::from_num_seconds_from_midnight_opt((us / 1_000_000) as u32, 0)
                .map(|t| t.format("%H:%M:%S").to_string())
                .unwrap_or_default();
            let off = -zone;
            CellValue::Text(format!(
                "{t}{}{:02}:{:02}",
                if off < 0 { '-' } else { '+' },
                off.abs() / 3600,
                (off.abs() % 3600) / 60
            ))
        }
        Type::TIMESTAMP | Type::TIMESTAMPTZ => {
            let us = be_i64(raw);
            if us == i64::MAX {
                return CellValue::Text("infinity".into());
            }
            if us == i64::MIN {
                return CellValue::Text("-infinity".into());
            }
            pg_epoch()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .checked_add_signed(ChronoDuration::microseconds(us))
                .map(CellValue::Timestamp)
                .unwrap_or_else(|| CellValue::Text(format!("timestamp({us})")))
        }
        Type::INTERVAL => CellValue::Text(interval_text(raw)),
        Type::UUID => {
            let h = hex(raw);
            CellValue::Text(format!(
                "{}-{}-{}-{}-{}",
                &h[0..8],
                &h[8..12],
                &h[12..16],
                &h[16..20],
                &h[20..32]
            ))
        }
        Type::INET | Type::CIDR => {
            let (fam, bits, is_cidr, n) = (raw[0], raw[1], raw[2], raw[3] as usize);
            let a = &raw[4..4 + n];
            let addr = if fam == 2 {
                std::net::Ipv4Addr::new(a[0], a[1], a[2], a[3]).to_string()
            } else {
                let mut o = [0u8; 16];
                o.copy_from_slice(&a[..16]);
                std::net::Ipv6Addr::from(o).to_string()
            };
            let max = if fam == 2 { 32 } else { 128 };
            if is_cidr == 0 && bits == max {
                CellValue::Text(addr)
            } else {
                CellValue::Text(format!("{addr}/{bits}"))
            }
        }
        Type::MACADDR => CellValue::Text(
            raw.iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(":"),
        ),
        Type::CHAR => CellValue::Text((raw[0] as char).to_string()),
        _ => text_or_bytes(raw),
    }
}

/// python: json/jsonb-скаляры приходили как str/int/bool, null -> None.
fn json_cell(v: serde_json::Value) -> CellValue {
    match v {
        serde_json::Value::Null => CellValue::Null,
        serde_json::Value::Bool(b) => CellValue::Bool(b),
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(i) => CellValue::Int(i),
            None => CellValue::Decimal(n.to_string()),
        },
        serde_json::Value::String(s) => CellValue::Text(s),
        other => CellValue::Json(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(ndigits: i16, weight: i16, sign: u16, dscale: i16, digits: &[u16]) -> Vec<u8> {
        let mut v = vec![];
        v.extend(ndigits.to_be_bytes());
        v.extend(weight.to_be_bytes());
        v.extend(sign.to_be_bytes());
        v.extend(dscale.to_be_bytes());
        for d in digits {
            v.extend(d.to_be_bytes());
        }
        v
    }

    #[test]
    fn numeric_decoding() {
        assert_eq!(decode_numeric(&num(2, 0, 0, 2, &[12, 5000])), "12.50");
        assert_eq!(decode_numeric(&num(1, 0, 0x4000, 0, &[7])), "-7");
        assert_eq!(decode_numeric(&num(2, 1, 0, 0, &[1, 2345])), "12345");
        assert_eq!(decode_numeric(&num(1, -1, 0, 4, &[123])), "0.0123");
        assert_eq!(decode_numeric(&num(0, 0, 0, 2, &[])), "0.00");
        assert_eq!(decode_numeric(&num(1, 1, 0, 0, &[3])), "30000");
        assert_eq!(decode_numeric(&num(0, 0, 0xC000, 0, &[])), "NaN");
    }

    #[test]
    fn scalar_decoding() {
        assert_eq!(decode(&Type::INT4, &5i32.to_be_bytes()), CellValue::Int(5));
        assert_eq!(decode(&Type::BOOL, &[1]), CellValue::Bool(true));
        assert_eq!(
            decode(&Type::TEXT, "привет".as_bytes()),
            CellValue::Text("привет".into())
        );
        assert_eq!(
            decode(&Type::FLOAT4, &0.1f32.to_be_bytes()),
            CellValue::Float(0.1)
        );
        let d = decode(&Type::DATE, &366i32.to_be_bytes());
        assert_eq!(
            d,
            CellValue::Date(NaiveDate::from_ymd_opt(2001, 1, 1).unwrap())
        );
        let ts = decode(&Type::TIMESTAMP, &(86_400_000_000i64).to_be_bytes());
        assert_eq!(
            ts,
            CellValue::Timestamp(
                NaiveDate::from_ymd_opt(2000, 1, 2)
                    .unwrap()
                    .and_hms_opt(0, 0, 0)
                    .unwrap()
            )
        );
        let uuid = decode(&Type::UUID, &[0x12u8; 16]);
        assert_eq!(
            uuid,
            CellValue::Text("12121212-1212-1212-1212-121212121212".into())
        );
        let j = decode(&Type::JSONB, b"\x01{\"a\": [1, 2]}");
        assert_eq!(j, CellValue::Json(serde_json::json!({"a": [1, 2]})));
    }

    #[test]
    fn array_decoding() {
        // int4[] {1,NULL,3}
        let mut b = vec![];
        b.extend(1i32.to_be_bytes()); // ndim
        b.extend(1i32.to_be_bytes()); // has null
        b.extend(23u32.to_be_bytes()); // int4
        b.extend(3i32.to_be_bytes()); // dim len
        b.extend(1i32.to_be_bytes()); // lbound
        for v in [Some(1i32), None, Some(3)] {
            match v {
                Some(x) => {
                    b.extend(4i32.to_be_bytes());
                    b.extend(x.to_be_bytes());
                }
                None => b.extend((-1i32).to_be_bytes()),
            }
        }
        assert_eq!(
            decode(&Type::INT4_ARRAY, &b),
            CellValue::Json(serde_json::json!([1, null, 3]))
        );
    }
}
