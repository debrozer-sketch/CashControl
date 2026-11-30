//! Пути. Внутри везде POSIX-вид с `/`; локальные Windows-пути — `C:/dir/file`.
//! Корень «Этот ПК» (список дисков) — `/` у локальной ФС под Windows.

/// Разбирает путь на (префикс диска, сегменты). `..` выше корня не уходит.
fn split(path: &str) -> (String, Vec<String>) {
    let p = path.trim().replace('\\', "/");
    let (drive, rest) =
        if p.len() >= 2 && p.as_bytes()[1] == b':' && p.as_bytes()[0].is_ascii_alphabetic() {
            (p[..2].to_uppercase(), p[2..].to_string())
        } else {
            (String::new(), p)
        };
    let mut stack: Vec<String> = vec![];
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            s => stack.push(s.to_string()),
        }
    }
    (drive, stack)
}

pub fn normalize(path: &str) -> String {
    let (drive, seg) = split(path);
    if seg.is_empty() {
        return if drive.is_empty() {
            "/".into()
        } else {
            format!("{drive}/")
        };
    }
    format!("{drive}/{}", seg.join("/"))
}

pub fn is_root(path: &str) -> bool {
    let n = normalize(path);
    n == "/" || (n.len() == 3 && n.ends_with(":/"))
}

pub fn parent(path: &str) -> Option<String> {
    let (drive, mut seg) = split(path);
    if seg.is_empty() {
        // корень диска -> «Этот ПК»
        return if drive.is_empty() {
            None
        } else {
            Some("/".into())
        };
    }
    seg.pop();
    Some(if seg.is_empty() {
        if drive.is_empty() {
            "/".into()
        } else {
            format!("{drive}/")
        }
    } else {
        format!("{drive}/{}", seg.join("/"))
    })
}

pub fn join(base: &str, child: &str) -> String {
    let c = child.replace('\\', "/");
    if c.starts_with('/') || (c.len() >= 2 && c.as_bytes()[1] == b':') {
        return normalize(&c);
    }
    let b = normalize(base);
    if b.ends_with('/') {
        normalize(&format!("{b}{c}"))
    } else {
        normalize(&format!("{b}/{c}"))
    }
}

pub fn file_name(path: &str) -> Option<String> {
    let (_, seg) = split(path);
    seg.last().cloned()
}

/// Все предки от корня к самому пути: для хлебных крошек.
pub fn ancestors(path: &str) -> Vec<(String, String)> {
    let (drive, seg) = split(path);
    let mut out = vec![];
    if drive.is_empty() {
        out.push(("/".to_string(), "/".to_string()));
    } else {
        out.push(("Этот ПК".to_string(), "/".to_string()));
        out.push((drive.to_string(), format!("{drive}/")));
    }
    let mut acc = drive.clone();
    for s in seg {
        acc = format!("{acc}/{s}");
        out.push((s, acc.clone()));
    }
    out
}

/// Имя допустимо как одно имя файла/папки (без разделителей, не `.`/`..`).
pub fn validate_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Имя не может быть пустым".into());
    }
    if n == "." || n == ".." {
        return Err("Недопустимое имя".into());
    }
    if n.contains('/') || n.contains('\\') {
        return Err("Имя не должно содержать «/» и «\\»".into());
    }
    if n.contains('\0') {
        return Err("Имя содержит недопустимый символ".into());
    }
    Ok(())
}

/// `dir` содержит `path` строго внутри (защита от копирования папки в себя).
pub fn is_inside(path: &str, dir: &str) -> bool {
    let (p, d) = (normalize(path), normalize(dir));
    p != d && (d == "/" || p.starts_with(&format!("{}/", d.trim_end_matches('/'))))
}

/// Расширение без точки в нижнем регистре.
pub fn extension(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// Новое имя при коллизии: `a.txt` -> `a (1).txt`.
pub fn alt_name(name: &str, n: u32) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{} ({}){}", &name[..i], n, &name[i..]),
        _ => format!("{name} ({n})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_paths() {
        assert_eq!(normalize(""), "/");
        assert_eq!(normalize("/a//b/./c/../d"), "/a/b/d");
        assert_eq!(normalize("a/b"), "/a/b");
        assert_eq!(normalize("c:\\Users\\x"), "C:/Users/x");
        assert_eq!(normalize("C:"), "C:/");
        assert_eq!(normalize("/.."), "/");
        assert_eq!(normalize("/../../a"), "/a");
    }

    #[test]
    fn parents_and_joins() {
        assert_eq!(parent("/a/b"), Some("/a".into()));
        assert_eq!(parent("/a"), Some("/".into()));
        assert_eq!(parent("/"), None);
        assert_eq!(parent("C:/a"), Some("C:/".into()));
        assert_eq!(parent("C:/"), Some("/".into()));
        assert_eq!(join("/a", "b"), "/a/b");
        assert_eq!(join("/a/", "b/c"), "/a/b/c");
        assert_eq!(join("/a", "/x"), "/x");
        assert_eq!(join("/", "x"), "/x");
        assert_eq!(join("C:/", "x"), "C:/x");
        assert_eq!(join("/a", "D:\\z"), "D:/z");
        assert_eq!(file_name("/a/b.txt"), Some("b.txt".into()));
        assert_eq!(file_name("/"), None);
    }

    #[test]
    fn crumbs_and_names() {
        let c = ancestors("/home/tc");
        assert_eq!(
            c,
            vec![
                ("/".into(), "/".into()),
                ("home".into(), "/home".into()),
                ("tc".into(), "/home/tc".into())
            ]
        );
        let w = ancestors("C:/Users");
        assert_eq!(w[0].0, "Этот ПК");
        assert_eq!(w[1], ("C:".into(), "C:/".into()));
        assert_eq!(w[2], ("Users".into(), "C:/Users".into()));
        assert!(validate_name("a.txt").is_ok());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name("  ").is_err());
        assert!(is_inside("/a/b/c", "/a/b"));
        assert!(!is_inside("/a/b", "/a/b"));
        assert!(!is_inside("/a/bc", "/a/b"));
        assert!(is_inside("/a", "/"));
        assert_eq!(alt_name("a.txt", 2), "a (2).txt");
        assert_eq!(alt_name(".bashrc", 1), ".bashrc (1)");
        assert_eq!(alt_name("dir", 3), "dir (3)");
        assert_eq!(extension("A.TXT"), "txt");
        assert_eq!(extension("noext"), "");
    }
}
