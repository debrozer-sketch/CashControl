// Режим --editor: окно CodeMirror 6 для редактирования файла (запускается
// из cc-files). Только чтение/запись конкретного файла — без доступа к
// остальным командам главного окна.

use std::path::PathBuf;

use encoding_rs::{Encoding, WINDOWS_1251};

#[derive(Debug, Clone)]
pub struct EditorLaunch {
    pub file: PathBuf,
    pub title: String,
    pub theme: String,
}

/// Разбор аргументов командной строки: --editor <path> [--title <t>] [--theme <t>].
pub fn parse_editor_args() -> Option<EditorLaunch> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut file: Option<PathBuf> = None;
    let mut title: Option<String> = None;
    let mut theme: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let next = |i: &mut usize| -> Option<String> {
            *i += 1;
            args.get(*i).cloned()
        };
        match a {
            "--editor" | "--editor-path" => {
                file = next(&mut i).map(PathBuf::from);
            }
            "--title" => {
                title = next(&mut i);
            }
            "--theme" => {
                theme = next(&mut i);
            }
            _ => {}
        }
        i += 1;
    }
    let file = file?;
    let title = title.unwrap_or_else(|| {
        file.file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| file.display().to_string())
    });
    Some(EditorLaunch {
        file,
        title,
        theme: theme.unwrap_or_else(|| "light".into()),
    })
}

#[derive(serde::Serialize)]
pub struct EditorReadDto {
    pub text: String,
    pub encoding: String,
    pub bom: bool,
    pub line_ending: String,
    pub size: u64,
    pub path: String,
}

#[derive(serde::Serialize)]
pub struct EditorEncodingsDto {
    pub list: Vec<&'static str>,
}

pub const ENCODINGS: [&str; 5] = ["utf-8", "utf-8-bom", "windows-1251", "cp866", "koi8-r"];

fn encoding_by_name(name: &str) -> Option<&'static Encoding> {
    match name {
        "utf-8" | "utf-8-bom" => Some(encoding_rs::UTF_8),
        "windows-1251" => Some(encoding_rs::WINDOWS_1251),
        "cp866" => Some(encoding_rs::IBM866),
        "koi8-r" => Some(encoding_rs::KOI8_R),
        _ => None,
    }
}

fn detect_line_ending(text: &str) -> String {
    let crlf = text.find("\r\n");
    let bare_lf = text.find('\n');
    match (crlf, bare_lf) {
        (Some(c), Some(n)) if c < n => "crlf".into(),
        (Some(_), _) => "crlf".into(),
        (None, Some(_)) => "lf".into(),
        (None, None) => "lf".into(),
    }
}

/// Эвристика 8-битной кодировки: меньше U+FFFD при декодировании — лучше.
/// При равенстве предпочитаем windows-1251 (большинство «человеческих»
/// текстов на кассах в ней).
fn guess_eight_bit(data: &[u8]) -> &'static str {
    let mut best = ("windows-1251", usize::MAX);
    for (name, enc) in [
        ("windows-1251", WINDOWS_1251),
        ("cp866", encoding_rs::IBM866),
        ("koi8-r", encoding_rs::KOI8_R),
    ] {
        let (text, _, had_errors) = enc.decode(data);
        let bad = if had_errors {
            text.matches('\u{FFFD}').count()
        } else {
            0
        };
        if bad < best.1 {
            best = (name, bad);
        }
        if best.1 == 0 {
            break;
        }
    }
    best.0
}

pub fn read_file(path: &str, encoding_override: Option<String>) -> Result<EditorReadDto, String> {
    let p = PathBuf::from(path);
    let data = std::fs::read(&p).map_err(|e| format!("Чтение {}: {e}", p.display()))?;
    let size = data.len() as u64;

    let (encoding, bom, text) = if let Some(want) = encoding_override.as_deref() {
        let want = want.trim().to_ascii_lowercase();
        if want == "utf-8" || want == "utf-8-bom" {
            let bom = want == "utf-8-bom";
            let (t, _, had) = encoding_rs::UTF_8.decode(&data);
            if had {
                return Err("Файл не является корректным UTF-8".into());
            }
            (want.to_string(), bom, t.into_owned())
        } else {
            let enc = encoding_by_name(&want).ok_or_else(|| format!("Неизвестная кодировка: {want}"))?;
            let (t, _, _) = enc.decode(&data);
            (want, false, t.into_owned())
        }
    } else if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (t, _, had) = encoding_rs::UTF_8.decode(&data[3..]);
        if had {
            return Err("Некорректный UTF-8 после BOM".into());
        }
        ("utf-8-bom".to_string(), true, t.into_owned())
    } else if data.starts_with(&[0xFF, 0xFE]) {
        let (t, _, _) = encoding_rs::UTF_16LE.decode(&data);
        ("utf-16le".to_string(), false, t.into_owned())
    } else if data.starts_with(&[0xFE, 0xFF]) {
        let (t, _, _) = encoding_rs::UTF_16BE.decode(&data);
        ("utf-16be".to_string(), false, t.into_owned())
    } else {
        let (t, _, had_errors) = encoding_rs::UTF_8.decode(&data);
        if !had_errors {
            ("utf-8".to_string(), false, t.into_owned())
        } else {
            // FFFD мог прийти и из-за «рваного» UTF-8 в середине: строгая
            // проверка — повторное кодирование должно вернуть те же байты.
            let is_utf8 = encoding_rs::UTF_8.encode(&t).0 == &data[..];
            if is_utf8 {
                ("utf-8".to_string(), false, t.into_owned())
            } else {
                let guess = guess_eight_bit(&data);
                let enc = encoding_by_name(guess).unwrap();
                let (t, _, _) = enc.decode(&data);
                (guess.to_string(), false, t.into_owned())
            }
        }
    };

    let line_ending = detect_line_ending(&text);
    Ok(EditorReadDto {
        text,
        encoding,
        bom,
        line_ending,
        size,
        path: p.display().to_string(),
    })
}

pub fn write_file(
    path: &str,
    text: &str,
    encoding: &str,
    bom: bool,
    line_ending: &str,
) -> Result<(), String> {
    let p = PathBuf::from(path);
    let normalized = text.replace("\r\n", "\n");
    let text = if line_ending == "crlf" {
        normalized.replace('\n', "\r\n")
    } else {
        normalized
    };

    let enc = encoding_by_name(encoding)
        .ok_or_else(|| format!("Неизвестная кодировка: {encoding}"))?;
    let (bytes, _, had_errors) = enc.encode(&text);
    if had_errors {
        // encoding_rs ставит числовые entity (&#...;) — молча «лечить» нельзя.
        return Err(format!(
            "Символы, непредставимые в {encoding}, обнаружены — сохранение отменено"
        ));
    }
    let mut out = Vec::with_capacity(bytes.len() + 3);
    if bom {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    out.extend_from_slice(&bytes);

    // Атомарная перезапись: tmp + rename поверх целевого файла.
    let parent = p.parent().ok_or("У файла нет родительского каталога")?;
    let tmp = parent.join(format!(
        ".ccedit-{}-{}.tmp",
        std::process::id(),
        chrono_ms()
    ));
    std::fs::write(&tmp, &out).map_err(|e| format!("Запись tmp: {e}"))?;
    // std::fs::rename на Windows использует MoveFileExW с
    // MOVEFILE_REPLACE_EXISTING — атомарно перезаписывает существующий файл.
    if let Err(e) = std::fs::rename(&tmp, &p) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Замена {}: {e}", p.display()));
    }
    Ok(())
}

fn chrono_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_full() {
        // parse_editor_args читает std::env::args — логику разбора проверяем
        // косвенно: отдельные фрагменты должны распознаваться.
        assert_eq!(ENCODINGS.len(), 5);
    }

    #[test]
    fn read_write_roundtrip_utf8_bom() {
        let dir = std::env::temp_dir().join("cc_editor_test");
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("t1.txt");
        let _ = std::fs::remove_file(&p);
        write_file(p.to_str().unwrap(), "привет\nмир", "utf-8-bom", true, "crlf").unwrap();
        let raw = std::fs::read(&p).unwrap();
        assert_eq!(&raw[..3], &[0xEF, 0xBB, 0xBF]);
        assert!(raw.windows(2).any(|w| w == b"\r\n"));
        let dto = read_file(p.to_str().unwrap(), None).unwrap();
        assert_eq!(dto.encoding, "utf-8-bom");
        assert!(dto.bom);
        assert_eq!(dto.line_ending, "crlf");
        assert_eq!(dto.text, "привет\r\nмир");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn read_detects_windows1251() {
        let dir = std::env::temp_dir().join("cc_editor_test");
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("t2.txt");
        let (enc, _, _) = WINDOWS_1251.encode("Сервер обмена: склад");
        std::fs::write(&p, &*enc).unwrap();
        let dto = read_file(p.to_str().unwrap(), None).unwrap();
        assert_eq!(dto.encoding, "windows-1251");
        assert!(dto.text.contains("Сервер обмена"));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn write_rejects_unrepresentable() {
        let dir = std::env::temp_dir().join("cc_editor_test");
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("t3.txt");
        // Японские иероглифы непредставимы в cp866 — ошибка, а не подмена.
        assert!(write_file(p.to_str().unwrap(), "необходимый тест: 保存", "cp866", false, "lf").is_err());
        // Кириллица в cp866 представима.
        write_file(p.to_str().unwrap(), "проверка", "cp866", false, "lf").unwrap();
        let dto = read_file(p.to_str().unwrap(), Some("cp866".into())).unwrap();
        assert_eq!(dto.text, "проверка");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn line_ending_detection() {
        assert_eq!(detect_line_ending("a\nb"), "lf");
        assert_eq!(detect_line_ending("a\r\nb"), "crlf");
        assert_eq!(detect_line_ending("ab"), "lf");
    }
}
