//! csv_import.py + экспорт из sql.py: кодировки, превью, чтение, запись.

use std::io::{Read, Write};
use std::path::Path;

use encoding_rs::{Encoding, UTF_8, WINDOWS_1251};
use encoding_rs_io::DecodeReaderBytesBuilder;
use serde_json::{Map, Value};

use crate::format::{fmt, hex, py_dumps};
use crate::value::{CellValue, CellValueExt};

pub const ENCODINGS: [&str; 3] = ["utf-8", "cp1251", "utf-8-sig"];
pub const DELIMITERS: [&str; 3] = [";", ",", "\t"];
pub const PREVIEW_ROWS: usize = 15;
/// Для превью читается только начало файла (фикс D2).
const PREVIEW_BYTES: u64 = 512 * 1024;

fn encoding(name: &str) -> &'static Encoding {
    match name {
        "cp1251" => WINDOWS_1251,
        _ => UTF_8,
    }
}

/// BOM срезается для utf-8 и utf-8-sig (фикс P6): иначе ломался автоподбор
/// первого заголовка.
fn decoded_reader<R: Read>(r: R, enc: &str) -> impl Read {
    DecodeReaderBytesBuilder::new()
        .encoding(Some(encoding(enc)))
        .bom_override(true)
        .build(r)
}

fn csv_reader<R: Read>(r: R, delim: &str) -> csv::Reader<R> {
    csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delim.as_bytes().first().copied().unwrap_or(b';'))
        .from_reader(r)
}

/// Первые `PREVIEW_ROWS` строк (потоково, без чтения всего файла).
pub fn read_preview(path: &Path, enc: &str, delim: &str) -> Result<Vec<Vec<String>>, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let limited = f.take(PREVIEW_BYTES);
    let mut rd = csv_reader(decoded_reader(limited, enc), delim);
    let mut rows = vec![];
    for rec in rd.records() {
        match rec {
            Ok(r) => rows.push(r.iter().map(String::from).collect::<Vec<_>>()),
            Err(e) => {
                if rows.is_empty() {
                    return Err(e.to_string());
                }
                break; // обрезанный на границе чтения хвост
            }
        }
        if rows.len() >= PREVIEW_ROWS {
            break;
        }
    }
    Ok(rows)
}

/// Потоковое чтение всех строк для импорта.
pub fn for_each_row(
    path: &Path,
    enc: &str,
    delim: &str,
    mut f: impl FnMut(usize, Vec<String>) -> Result<(), String>,
) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut rd = csv_reader(decoded_reader(file, enc), delim);
    for (i, rec) in rd.records().enumerate() {
        let rec = rec.map_err(|e| e.to_string())?;
        f(i, rec.iter().map(String::from).collect())?;
    }
    Ok(())
}

/// Валидация маппинга диалога (D7): заблокированная кнопка + причина.
pub fn validate_mapping(ncols: usize, mapping: &[Option<usize>]) -> Result<(), String> {
    if ncols == 0 {
        return Err("файл пуст".into());
    }
    let used: Vec<usize> = mapping.iter().flatten().copied().collect();
    if used.is_empty() {
        return Err("не выбрано ни одной колонки".into());
    }
    let mut seen = std::collections::HashSet::new();
    for u in &used {
        if !seen.insert(*u) {
            return Err("одна колонка таблицы выбрана несколько раз".into());
        }
    }
    Ok(())
}

/// Автоподбор: индекс цели по имени заголовка.
pub fn auto_map(header: &str, targets: &[String]) -> Option<usize> {
    targets.iter().position(|t| t == header)
}

// ---------- экспорт ----------

/// `_csv_cell`.
pub fn csv_cell(v: &CellValue, safe: bool) -> String {
    match v {
        CellValue::Null => String::new(),
        CellValue::Bool(b) => (if *b { "true" } else { "false" }).into(),
        CellValue::Json(j) => py_dumps(j),
        CellValue::Date(_) | CellValue::Time(_) | CellValue::Timestamp(_) | CellValue::Bytes(_) => {
            fmt(v)
        }
        other => {
            let s = other.as_str();
            if safe && matches!(s.chars().next(), Some('=' | '+' | '-' | '@')) {
                format!("'{s}")
            } else {
                s
            }
        }
    }
}

/// `_json_value`.
pub fn json_value(v: &CellValue) -> Value {
    match v {
        CellValue::Null => Value::Null,
        CellValue::Bool(b) => Value::Bool(*b),
        CellValue::Int(i) => Value::from(*i),
        CellValue::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(crate::format::py_float(*f))),
        CellValue::Decimal(s) => {
            serde_json::from_str::<Value>(s).unwrap_or_else(|_| Value::String(s.clone()))
        }
        CellValue::Text(s) => Value::String(s.clone()),
        CellValue::Json(j) => j.clone(),
        CellValue::Bytes(b) => Value::String(format!("\\x{}", hex(b))),
        other => Value::String(fmt(other)),
    }
}

fn csv_field(s: &str, single: bool) -> String {
    let need = s.is_empty() && single
        || s.contains(';')
        || s.contains('"')
        || s.contains('\r')
        || s.contains('\n');
    if need {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// CSV как csv.writer(delimiter=';') в `utf-8-sig`: BOM, `\r\n`, QUOTE_MINIMAL.
pub fn csv_bytes(names: &[String], rows: &[Vec<CellValue>]) -> Vec<u8> {
    let mut out = vec![0xEF, 0xBB, 0xBF];
    let line = |cells: Vec<String>, out: &mut Vec<u8>| {
        let single = cells.len() == 1;
        let l = cells
            .iter()
            .map(|c| csv_field(c, single))
            .collect::<Vec<_>>()
            .join(";");
        out.extend(l.as_bytes());
        out.extend(b"\r\n");
    };
    line(names.to_vec(), &mut out);
    for r in rows {
        line(r.iter().map(|v| csv_cell(v, true)).collect(), &mut out);
    }
    out
}

/// JSON построчно: `[{...},\n{...}]`.
pub fn json_text(names: &[String], rows: &[Vec<CellValue>], per_line: bool) -> String {
    let obj = |r: &Vec<CellValue>| {
        let mut m = Map::new();
        for (n, v) in names.iter().zip(r) {
            m.insert(n.clone(), json_value(v));
        }
        py_dumps(&Value::Object(m))
    };
    let sep = if per_line { ",\n" } else { ", " };
    format!("[{}]", rows.iter().map(obj).collect::<Vec<_>>().join(sep))
}

/// Запись файла экспорта. Возвращает число строк.
pub fn write_export(
    path: &Path,
    fmt_: &str,
    names: &[String],
    rows: &[Vec<CellValue>],
    per_line: bool,
) -> Result<usize, String> {
    let mut f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    if fmt_ == "csv" {
        f.write_all(&csv_bytes(names, rows))
            .map_err(|e| e.to_string())?;
    } else {
        f.write_all(json_text(names, rows, per_line).as_bytes())
            .map_err(|e| e.to_string())?;
    }
    Ok(rows.len())
}

/// TSV для буфера обмена (`_copy_result`).
pub fn tsv(rows: &[Vec<CellValue>]) -> String {
    rows.iter()
        .map(|r| {
            r.iter()
                .map(|v| csv_cell(v, false))
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formula_guard() {
        assert_eq!(
            csv_cell(&CellValue::Text("=HYPERLINK(1)".into()), true),
            "'=HYPERLINK(1)"
        );
        assert_eq!(csv_cell(&CellValue::Text("=x".into()), false), "=x");
        assert_eq!(csv_cell(&CellValue::Text("-5".into()), true), "'-5");
        assert_eq!(csv_cell(&CellValue::Null, true), "");
        assert_eq!(csv_cell(&CellValue::Bool(true), true), "true");
    }

    #[test]
    fn csv_like_python() {
        let b = csv_bytes(
            &["a".into(), "b".into()],
            &[
                vec![
                    CellValue::Text("x;y".into()),
                    CellValue::Text("q\"z".into()),
                ],
                vec![CellValue::Int(1), CellValue::Null],
            ],
        );
        assert_eq!(&b[..3], &[0xEF, 0xBB, 0xBF]);
        assert_eq!(
            String::from_utf8(b[3..].to_vec()).unwrap(),
            "a;b\r\n\"x;y\";\"q\"\"z\"\r\n1;\r\n"
        );
    }

    #[test]
    fn json_like_python() {
        let t = json_text(
            &["n".into(), "v".into()],
            &[
                vec![CellValue::Text("é".into()), CellValue::Int(1)],
                vec![CellValue::Null, CellValue::Decimal("1.50".into())],
            ],
            true,
        );
        assert_eq!(t, "[{\"n\": \"é\", \"v\": 1},\n{\"n\": null, \"v\": 1.50}]");
    }

    #[test]
    fn mapping_validation() {
        assert!(validate_mapping(0, &[]).is_err());
        assert!(validate_mapping(2, &[None, None]).is_err());
        assert!(validate_mapping(2, &[Some(0), Some(0)]).is_err());
        assert!(validate_mapping(2, &[Some(0), None]).is_ok());
    }

    #[test]
    fn preview_and_encodings() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.csv");
        std::fs::write(&p, b"\xEF\xBB\xBFid;name\n1;\"a;b\"\n2;\xD0\xB1\n").unwrap();
        let r = read_preview(&p, "utf-8", ";").unwrap();
        assert_eq!(r[0], vec!["id", "name"]);
        assert_eq!(r[1][1], "a;b");
        let (bytes, _, _) = WINDOWS_1251.encode("id;имя\n1;да\n");
        std::fs::write(&p, &*bytes).unwrap();
        let r = read_preview(&p, "cp1251", ";").unwrap();
        assert_eq!(r[0][1], "имя");
        let mut n = 0;
        for_each_row(&p, "cp1251", ";", |_, _| {
            n += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(n, 2);
    }
}
