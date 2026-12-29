use proptest::prelude::*;

use super::path::{PathError, SafeRelPath};

fn is_reserved_windows_base(seg: &str) -> bool {
    let base = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

proptest! {
    #[test]
    fn prop_parse_never_panics(s in any::<String>()) {
        let _ = SafeRelPath::parse(&s);
    }

    #[test]
    fn prop_invariants_on_valid(
        segs in proptest::collection::vec("[a-zA-Z0-9_ -]{1,12}", 1..4)
    ) {
        let rel = segs.join("/");
        if let Ok(p) = SafeRelPath::parse(&rel) {
            prop_assert!(!p.segments().is_empty());
            for s in p.segments() {
                prop_assert!(!s.is_empty());
                prop_assert!(s != "." && s != "..");
                prop_assert!(!s.ends_with('.') && !s.ends_with(' '));
                prop_assert!(!s.contains('/') && !s.contains('\\'));
                prop_assert!(!s.chars().any(|c| c.is_control()));
                prop_assert!(!s.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')));
                prop_assert!(!is_reserved_windows_base(s));
            }
        }
    }
}

#[test]
fn regress_rejects_windows_traps() {
    for bad in [
        "../secret.txt",
        "C:/secret.txt",
        "C:foo",
        "bin/./cc.exe",
        "bin\\..\\cc.exe",
        "file.exe:hidden",
        "app.dll:$DATA",
        "CON",
        "nul.txt",
        "COM1.log",
        "bin/app.exe.",
        "dir /file",
        "a\u{0001}b",
        "a<b",
        "a|b",
        "",
        "bin//cc.exe",
        "bin/",
        "\\\\server\\share",
    ] {
        assert!(SafeRelPath::parse(bad).is_err(), "должен быть отклонён: {bad:?}");
    }
}

#[test]
fn regress_reserved_windows_names_rejected() {
    for bad in [
        "CON", "nul.txt", "COM1.log", "aux", "PRN.bin", "lpt9.dat", "dir/CON/file.txt",
    ] {
        assert!(
            matches!(SafeRelPath::parse(bad), Err(PathError::ReservedName(_))),
            "должно быть зарезервированное имя: {bad:?}"
        );
    }
}

#[test]
fn regress_illegal_chars_and_controls_rejected() {
    for bad in ["a<b", "a>b", "a:b", "a\"b", "a|b", "a?b", "a*b", "a\u{0000}b", "a\u{0001}b", "a\tb", "a\u{007f}b"] {
        assert!(
            matches!(SafeRelPath::parse(bad), Err(PathError::IllegalChar(_))),
            "должен быть недопустимый символ: {bad:?}"
        );
    }
}

#[test]
fn regress_accepts_cyrillic_printable() {
    let p = SafeRelPath::parse("папка/файл.txt").unwrap();
    assert_eq!(p.segments(), &["папка".to_string(), "файл.txt".to_string()]);
}

#[test]
fn regress_accepts_normal_paths() {
    let p = SafeRelPath::parse("bin/cc-dbui.exe").unwrap();
    assert_eq!(p.segments(), &["bin".to_string(), "cc-dbui.exe".to_string()]);
    let p2 = SafeRelPath::parse("extensions/папка/файл.txt").unwrap();
    assert_eq!(p2.segments().len(), 3);
    let p3 = SafeRelPath::parse("a b/c d").unwrap();
    assert_eq!(p3.segments(), &["a b".to_string(), "c d".to_string()]);
}

#[test]
fn regress_error_display_texts() {
    assert_eq!(PathError::Empty.to_string(), "пустой путь");
    assert_eq!(PathError::EmptySegment.to_string(), "пустой сегмент пути");
    assert_eq!(PathError::Absolute.to_string(), "абсолютный путь запрещён");
    assert_eq!(PathError::Traversal.to_string(), "сегмент . или .. запрещён");
    assert_eq!(PathError::IllegalChar(':').to_string(), "недопустимый символ пути: ':'");
    assert_eq!(
        PathError::ReservedName("CON".into()).to_string(),
        "зарезервированное имя Windows: CON"
    );
    assert_eq!(
        PathError::TrailingDotOrSpace.to_string(),
        "сегмент оканчивается точкой или пробелом"
    );
}

#[test]
fn regress_error_variants() {
    assert_eq!(SafeRelPath::parse(""), Err(PathError::Empty));
    assert_eq!(SafeRelPath::parse("/x"), Err(PathError::Absolute));
    assert_eq!(SafeRelPath::parse("a/../b"), Err(PathError::Traversal));
    assert_eq!(SafeRelPath::parse("a/b."), Err(PathError::TrailingDotOrSpace));
    assert_eq!(SafeRelPath::parse("a/b:c"), Err(PathError::IllegalChar(':')));
    assert_eq!(SafeRelPath::parse("CON.txt"), Err(PathError::ReservedName("CON.txt".into())));
}
