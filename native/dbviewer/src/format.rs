//! Порт formatting.py: `_fmt`, `_kind`, `_parse_value`, `_human`, квотирование,
//! а также python-совместимый JSON/float (json.dumps, repr(float)).

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

use crate::value::{iso_datetime, iso_time, CellValue};

// ---------- квотирование ----------

/// `_qi` / `_ident`: идентификатор в двойных кавычках.
pub fn qi(n: &str) -> String {
    format!("\"{}\"", n.replace('"', "\"\""))
}

/// `_qtable`: "schema"."table".
pub fn qtable(s: &str, t: &str) -> String {
    format!("{}.{}", qi(s), qi(t))
}

pub fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

// ---------- python float repr ----------

/// `str(float)` как в Python: кратчайшее представление, экспонента при
/// exp < -4 или exp >= 16, всегда есть `.0` у целых.
pub fn py_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        };
    }
    // `{:e}` даёт кратчайшие значащие цифры: "1.2345e2"
    let e = format!("{f:e}");
    let (mant, exp) = e.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let neg = mant.starts_with('-');
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let sign = if neg { "-" } else { "" };
    if (-4..16).contains(&exp) {
        let n = digits.len() as i32;
        let body = if exp >= 0 {
            if n <= exp + 1 {
                format!("{}{}.0", digits, "0".repeat((exp + 1 - n) as usize))
            } else {
                format!(
                    "{}.{}",
                    &digits[..(exp + 1) as usize],
                    &digits[(exp + 1) as usize..]
                )
            }
        } else {
            format!("0.{}{}", "0".repeat((-exp - 1) as usize), digits)
        };
        format!("{sign}{body}")
    } else {
        let m = if digits.len() == 1 {
            digits.clone()
        } else {
            format!("{}.{}", &digits[..1], &digits[1..])
        };
        format!(
            "{sign}{m}e{}{:02}",
            if exp < 0 { '-' } else { '+' },
            exp.abs()
        )
    }
}

// ---------- python json.dumps ----------

fn dumps_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn dumps_into(v: &Value, indent: Option<usize>, level: usize, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => dumps_str(s, out),
        Value::Array(a) => {
            if a.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                match indent {
                    Some(n) => {
                        if i > 0 {
                            out.push(',');
                        }
                        out.push('\n');
                        out.push_str(&" ".repeat(n * (level + 1)));
                    }
                    None => {
                        if i > 0 {
                            out.push_str(", ");
                        }
                    }
                }
                dumps_into(x, indent, level + 1, out);
            }
            if let Some(n) = indent {
                out.push('\n');
                out.push_str(&" ".repeat(n * level));
            }
            out.push(']');
        }
        Value::Object(m) => {
            if m.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                match indent {
                    Some(n) => {
                        if i > 0 {
                            out.push(',');
                        }
                        out.push('\n');
                        out.push_str(&" ".repeat(n * (level + 1)));
                    }
                    None => {
                        if i > 0 {
                            out.push_str(", ");
                        }
                    }
                }
                dumps_str(k, out);
                out.push_str(": ");
                dumps_into(x, indent, level + 1, out);
            }
            if let Some(n) = indent {
                out.push('\n');
                out.push_str(&" ".repeat(n * level));
            }
            out.push('}');
        }
    }
}

/// `json.dumps(v, ensure_ascii=False)`: разделители `', '` и `': '`.
pub fn py_dumps(v: &Value) -> String {
    let mut s = String::new();
    dumps_into(v, None, 0, &mut s);
    s
}

/// `json.dumps(v, ensure_ascii=False, indent=n)`.
pub fn py_dumps_indent(v: &Value, n: usize) -> String {
    let mut s = String::new();
    dumps_into(v, Some(n), 0, &mut s);
    s
}

// ---------- _fmt ----------

/// `_fmt`: значение -> текст ячейки.
pub fn fmt(v: &CellValue) -> String {
    match v {
        CellValue::Null => "NULL".into(),
        CellValue::Bool(b) => (if *b { "true" } else { "false" }).into(),
        CellValue::Int(i) => i.to_string(),
        CellValue::Float(f) => py_float(*f),
        CellValue::Decimal(s) | CellValue::Text(s) => s.clone(),
        CellValue::Bytes(b) => format!("\\x{}", hex(b)),
        CellValue::Json(j) => py_dumps(j),
        CellValue::Date(d) => d.format("%Y-%m-%d").to_string(),
        CellValue::Time(t) => t.format("%H:%M:%S").to_string(),
        CellValue::Timestamp(dt) => dt.format("%Y-%m-%d %H:%M:%S").to_string(),
    }
}

// ---------- _kind ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Int,
    Num,
    Float,
    Bool,
    Ts,
    Date,
    Time,
    Json,
    Text,
    Other,
}

/// `_kind`: format_type PG -> категория.
pub fn kind(t: &str) -> Kind {
    let t = t.to_lowercase();
    if t.ends_with("[]") {
        return Kind::Other;
    }
    let sw = |ps: &[&str]| ps.iter().any(|p| t.starts_with(p));
    if sw(&[
        "smallint",
        "integer",
        "bigint",
        "int2",
        "int4",
        "int8",
        "oid",
        "serial",
        "bigserial",
        "smallserial",
    ]) {
        Kind::Int
    } else if sw(&["numeric", "decimal", "money"]) {
        Kind::Num
    } else if sw(&["real", "double precision", "float4", "float8"]) {
        Kind::Float
    } else if t.starts_with("bool") {
        Kind::Bool
    } else if t.starts_with("timestamp") {
        Kind::Ts
    } else if t.starts_with("date") {
        Kind::Date
    } else if t.starts_with("time") {
        Kind::Time
    } else if t.starts_with("json") {
        Kind::Json
    } else {
        Kind::Text
    }
}

/// `_EDITABLE`: правка разрешена всем kind, кроме `other` (массивы).
pub fn editable_kind(k: Kind) -> bool {
    k != Kind::Other
}

// ---------- _parse_value ----------

fn re(cell: &'static OnceLock<Regex>, p: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(p).unwrap())
}

fn parse_int(s: &str) -> Result<i64, String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(&R, r"^[+-]?\d+(_\d+)*$");
    if !r.is_match(s) {
        return Err(format!("invalid literal for int() with base 10: '{s}'"));
    }
    let clean: String = s.chars().filter(|c| *c != '_').collect();
    clean
        .parse::<i64>()
        .map_err(|_| format!("число вне диапазона int8: '{s}'"))
}

fn parse_decimal(s: &str) -> Result<String, String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(
        &R,
        r"(?i)^[+-]?((\d+(_\d+)*(\.(\d+(_\d+)*)?)?|\.\d+(_\d+)*)(e[+-]?\d+)?|inf(inity)?|nan)$",
    );
    if r.is_match(s) {
        Ok(s.replace('_', ""))
    } else {
        Err("[<class 'decimal.ConversionSyntax'>]".into())
    }
}

fn parse_float(s: &str) -> Result<f64, String> {
    let clean: String = s.chars().filter(|c| *c != '_').collect();
    clean
        .parse::<f64>()
        .map_err(|_| format!("could not convert string to float: '{s}'"))
}

fn parse_time(s: &str) -> Result<NaiveTime, String> {
    let bad = || format!("Invalid isoformat string: '{s}'");
    let core = s.trim_end_matches('Z');
    // отрезаем смещение зоны: время хранится без неё
    let core = match core.rfind(['+', '-']) {
        Some(i) if i > 0 => &core[..i],
        _ => core,
    };
    for f in ["%H:%M:%S%.f", "%H:%M:%S", "%H:%M", "%H"] {
        if let Ok(t) = NaiveTime::parse_from_str(core, f) {
            return Ok(t);
        }
    }
    // «HHMMSS»
    if core.len() == 6 && core.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(t) = NaiveTime::parse_from_str(core, "%H%M%S") {
            return Ok(t);
        }
    }
    Err(bad())
}

fn parse_date(s: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(s, "%Y%m%d"))
        .map_err(|_| format!("Invalid isoformat string: '{s}'"))
}

/// Возвращает строку-параметр вида `str(datetime)` (aware).
fn parse_ts(s: &str) -> Result<String, String> {
    let bad = || format!("Invalid isoformat string: '{s}'");
    let t = s.replace('Z', "+00:00");
    // с зоной
    for f in [
        "%Y-%m-%d %H:%M:%S%.f%:z",
        "%Y-%m-%dT%H:%M:%S%.f%:z",
        "%Y-%m-%d %H:%M:%S%.f%z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M%:z",
        "%Y-%m-%dT%H:%M%:z",
    ] {
        if let Ok(dt) = DateTime::parse_from_str(&t, f) {
            let off = dt.offset().local_minus_utc();
            let sign = if off < 0 { '-' } else { '+' };
            let a = off.abs();
            let z = if a % 60 == 0 {
                format!("{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
            } else {
                format!("{sign}{:02}:{:02}:{:02}", a / 3600, (a % 3600) / 60, a % 60)
            };
            return Ok(format!("{}{}", iso_datetime(&dt.naive_local()), z));
        }
    }
    // naive -> UTC
    let naive: Option<NaiveDateTime> = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(&t, f).ok())
    .or_else(|| {
        NaiveDate::parse_from_str(&t, "%Y-%m-%d")
            .ok()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
    });
    match naive {
        Some(n) => Ok(format!("{}+00:00", iso_datetime(&n))),
        None => Err(bad()),
    }
}

/// `_parse_value`: текст ячейки -> **строковый параметр** для
/// `(($n::text)::type)` (в python возвращалось python-значение, которое тут же
/// превращалось в строку через `_py_to_param`; результат одинаков).
///
/// `Ok(None)` — NULL. Ошибка: `«text» не разобрать как coltype: ...`.
pub fn parse_value(text: &str, coltype: &str) -> Result<Option<String>, String> {
    let s = text.trim();
    if s.is_empty() || s.to_uppercase() == "NULL" {
        return Ok(None);
    }
    let k = kind(coltype);
    let wrap = |e: String| format!("«{text}» не разобрать как {coltype}: {e}");
    let r: Result<String, String> = match k {
        Kind::Int => parse_int(s).map(|i| i.to_string()),
        Kind::Num => parse_decimal(s),
        Kind::Float => parse_float(s).map(py_float),
        Kind::Bool => {
            let low = s.to_lowercase();
            match low.as_str() {
                "true" | "t" | "1" | "yes" | "да" => Ok("true".into()),
                "false" | "f" | "0" | "no" | "нет" => Ok("false".into()),
                _ => Err(format!("ожидалось true/false, а не «{text}»")),
            }
        }
        Kind::Time => parse_time(s).map(|t| iso_time(&t)),
        Kind::Date => parse_date(s).map(|d| d.format("%Y-%m-%d").to_string()),
        Kind::Ts => parse_ts(s),
        Kind::Json => serde_json::from_str::<Value>(s)
            .map(|v| py_dumps(&v))
            .map_err(|e| e.to_string()),
        Kind::Text | Kind::Other => return Ok(Some(text.to_string())),
    };
    r.map(Some).map_err(wrap)
}

// ---------- _human ----------

/// `_human`: сообщение ошибки -> одна строка, не длиннее 300 символов.
pub fn human_msg(raw: &str, fallback: &str) -> String {
    let s = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = s.chars().count();
    if n > 300 {
        let cut: String = s.chars().take(300).collect();
        format!("{cut}…")
    } else if s.is_empty() {
        fallback.to_string()
    } else {
        s
    }
}

pub fn micros(t: &NaiveTime) -> u32 {
    t.nanosecond() / 1000
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn floats_like_python() {
        assert_eq!(py_float(1.0), "1.0");
        assert_eq!(py_float(0.1), "0.1");
        assert_eq!(py_float(-2.5), "-2.5");
        assert_eq!(py_float(1e16), "1e+16");
        assert_eq!(py_float(1e15), "1000000000000000.0");
        assert_eq!(py_float(1.5e-7), "1.5e-07");
        assert_eq!(py_float(0.0001), "0.0001");
        assert_eq!(py_float(0.00001), "1e-05");
        assert_eq!(py_float(123456.789), "123456.789");
        assert_eq!(py_float(f64::INFINITY), "inf");
    }

    #[test]
    fn dumps_like_python() {
        let v = json!({"a": 1, "b": [1, 2, {"c": "д"}], "e": [], "f": {}});
        assert_eq!(
            py_dumps(&v),
            r#"{"a": 1, "b": [1, 2, {"c": "д"}], "e": [], "f": {}}"#
        );
        let p = py_dumps_indent(&json!({"a": [1, 2], "b": {}}), 2);
        assert_eq!(p, "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {}\n}");
    }

    #[test]
    fn fmt_values() {
        assert_eq!(fmt(&CellValue::Null), "NULL");
        assert_eq!(fmt(&CellValue::Bool(false)), "false");
        assert_eq!(fmt(&CellValue::Bytes(vec![1, 255])), "\\x01ff");
        let d = NaiveDate::from_ymd_opt(2026, 5, 6).unwrap();
        assert_eq!(fmt(&CellValue::Date(d)), "2026-05-06");
        assert_eq!(
            fmt(&CellValue::Timestamp(
                d.and_hms_micro_opt(1, 2, 3, 999).unwrap()
            )),
            "2026-05-06 01:02:03"
        );
        assert_eq!(fmt(&CellValue::Json(json!([1, "x"]))), r#"[1, "x"]"#);
    }

    #[test]
    fn kinds() {
        assert_eq!(kind("integer"), Kind::Int);
        assert_eq!(kind("bigint"), Kind::Int);
        assert_eq!(kind("numeric(10,2)"), Kind::Num);
        assert_eq!(kind("double precision"), Kind::Float);
        assert_eq!(kind("boolean"), Kind::Bool);
        assert_eq!(kind("timestamp with time zone"), Kind::Ts);
        assert_eq!(kind("timestamp without time zone"), Kind::Ts);
        assert_eq!(kind("date"), Kind::Date);
        assert_eq!(kind("time without time zone"), Kind::Time);
        assert_eq!(kind("jsonb"), Kind::Json);
        assert_eq!(kind("character varying(50)"), Kind::Text);
        assert_eq!(kind("integer[]"), Kind::Other);
        assert_eq!(kind("interval"), Kind::Text);
        assert!(!editable_kind(Kind::Other));
    }

    #[test]
    fn parse() {
        assert_eq!(parse_value("", "integer").unwrap(), None);
        assert_eq!(parse_value(" null ", "text").unwrap(), None);
        assert_eq!(parse_value(" 42 ", "integer").unwrap().unwrap(), "42");
        assert!(parse_value("abc", "integer")
            .unwrap_err()
            .contains("не разобрать как integer"));
        assert_eq!(
            parse_value("12.50", "numeric(10,2)").unwrap().unwrap(),
            "12.50"
        );
        assert_eq!(parse_value("да", "boolean").unwrap().unwrap(), "true");
        assert_eq!(parse_value("Нет", "boolean").unwrap().unwrap(), "false");
        assert!(parse_value("maybe", "boolean").is_err());
        assert_eq!(
            parse_value("2026-01-02", "date").unwrap().unwrap(),
            "2026-01-02"
        );
        assert_eq!(
            parse_value("10:20:30", "time").unwrap().unwrap(),
            "10:20:30"
        );
        assert_eq!(
            parse_value("2026-01-02 03:04:05", "timestamp with time zone")
                .unwrap()
                .unwrap(),
            "2026-01-02 03:04:05+00:00"
        );
        assert_eq!(
            parse_value("2026-01-02T03:04:05Z", "timestamp")
                .unwrap()
                .unwrap(),
            "2026-01-02 03:04:05+00:00"
        );
        assert_eq!(
            parse_value("2026-01-02 03:04:05+03:00", "timestamptz")
                .unwrap()
                .unwrap(),
            "2026-01-02 03:04:05+03:00"
        );
        assert_eq!(
            parse_value(r#"{"a":1}"#, "jsonb").unwrap().unwrap(),
            r#"{"a": 1}"#
        );
        assert!(parse_value("{oops", "json").is_err());
        // текст не обрезается
        assert_eq!(parse_value("  hi ", "text").unwrap().unwrap(), "  hi ");
        assert_eq!(
            parse_value("1e3", "double precision").unwrap().unwrap(),
            "1000.0"
        );
    }

    #[test]
    fn human() {
        assert_eq!(human_msg("a\n  b\tc", "X"), "a b c");
        assert_eq!(human_msg("", "Fallback"), "Fallback");
        let long = "x".repeat(400);
        assert_eq!(human_msg(&long, "").chars().count(), 301);
    }
}
