
use chrono::{Duration as ChronoDuration, NaiveDate, NaiveTime};
use tokio_postgres::types::{FromSql, Kind as PgKind, Type};
use tokio_postgres::Row;

use crate::session::CellValue;

pub const STATEMENT_TIMEOUT_MS: u64 = 120_000;
pub const SESSION_TIMEZONE: &str = "UTC";
pub const CONNECT_TIMEOUT_S: f64 = 5.0;

pub fn cell_value(row: &Row, index: usize) -> CellValue {
    let column = &row.columns()[index];
    let raw: Option<Raw> = match row.try_get(index) {
        Ok(r) => r,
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

fn pg_epoch() -> NaiveDate {
    NaiveDate::from_ymd_opt(2000, 1, 1).unwrap()
}

pub fn decode_numeric(b: &[u8]) -> String {
    cc_kernel::pg::decode_numeric(b).unwrap_or_default()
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

fn interval_text(b: &[u8]) -> Result<String, cc_kernel::pg::WireError> {
    use cc_kernel::pg::wire;
    let micros = wire::i64(wire::slice(b, 0, 8)?)?;
    let days = wire::i32(wire::slice(b, 8, 4)?)?;
    let months = wire::i32(wire::slice(b, 12, 4)?)?;
    let mut parts = vec![];
    let (y, m) = (months / 12, months % 12);
    if y != 0 {
        parts.push(format!("{y} year{}", if y.unsigned_abs() == 1 { "" } else { "s" }));
    }
    if m != 0 {
        parts.push(format!("{m} mon{}", if m.unsigned_abs() == 1 { "" } else { "s" }));
    }
    if days != 0 {
        parts.push(format!(
            "{days} day{}",
            if days.unsigned_abs() == 1 { "" } else { "s" }
        ));
    }
    if micros != 0 || parts.is_empty() {
        let neg = micros < 0;
        let a = micros.unsigned_abs();
        let (h, rem) = (a / 3_600_000_000, a % 3_600_000_000);
        let (mi, rem) = (rem / 60_000_000, rem % 60_000_000);
        let (s, us) = (rem / 1_000_000, rem % 1_000_000);
        let mut t = format!("{}{:02}:{:02}:{:02}", if neg { "-" } else { "" }, h, mi, s);
        if us != 0 {
            t.push_str(format!(".{us:06}").trim_end_matches('0'));
        }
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
        let mut out = Vec::with_capacity(dims[0].min(raw.len() / 4));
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
        Type::JSONB => {
            match serde_json::from_slice::<serde_json::Value>(raw.get(1..).unwrap_or(&[])) {
                Ok(v) => json_cell(v),
                Err(_) => text_or_bytes(raw),
            }
        }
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
            let off = -(zone as i64);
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
        let mut b = vec![];
        b.extend(1i32.to_be_bytes());
        b.extend(1i32.to_be_bytes());
        b.extend(23u32.to_be_bytes());
        b.extend(3i32.to_be_bytes());
        b.extend(1i32.to_be_bytes());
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

    #[test]
    fn regress_short_buffers_do_not_panic() {
        for ty in [
            Type::BOOL,
            Type::INT2,
            Type::INT4,
            Type::INT8,
            Type::OID,
            Type::FLOAT4,
            Type::FLOAT8,
            Type::MONEY,
            Type::NUMERIC,
            Type::DATE,
            Type::TIME,
            Type::TIMETZ,
            Type::TIMESTAMP,
            Type::INTERVAL,
            Type::UUID,
            Type::INET,
            Type::CHAR,
            Type::JSONB,
            Type::INT4_ARRAY,
        ] {
            let _ = decode(&ty, &[]);
            let _ = decode(&ty, &[1, 2]);
        }
    }

    #[test]
    fn regress_interval_extreme_values_do_not_panic() {
        let interval = |micros: i64, days: i32, months: i32| {
            let mut b = Vec::new();
            b.extend(micros.to_be_bytes());
            b.extend(days.to_be_bytes());
            b.extend(months.to_be_bytes());
            b
        };
        assert_eq!(
            decode(&Type::INTERVAL, &interval(0, i32::MIN, 0)),
            CellValue::Text("-2147483648 days".into())
        );
        assert!(matches!(
            decode(&Type::INTERVAL, &interval(0, 0, i32::MIN)),
            CellValue::Text(_)
        ));
        assert!(matches!(
            decode(&Type::INTERVAL, &interval(i64::MIN, 0, 0)),
            CellValue::Text(_)
        ));
        assert!(matches!(
            decode(&Type::INTERVAL, &interval(i64::MIN, i32::MIN, i32::MIN)),
            CellValue::Text(_)
        ));
    }

    #[test]
    fn regress_array_extreme_dimension_does_not_panic() {
        let mut b = Vec::new();
        b.extend(1i32.to_be_bytes());
        b.extend(0i32.to_be_bytes());
        b.extend(23u32.to_be_bytes());
        b.extend(i32::MAX.to_be_bytes());
        b.extend(1i32.to_be_bytes());
        assert!(matches!(decode(&Type::INT4_ARRAY, &b), CellValue::Bytes(_)));
    }
}
