use proptest::prelude::*;

use super::path::{PathError, SafeRelPath};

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
fn regress_accepts_normal_paths() {
    let p = SafeRelPath::parse("bin/cc-dbui.exe").unwrap();
    assert_eq!(p.segments(), &["bin".to_string(), "cc-dbui.exe".to_string()]);
    let p2 = SafeRelPath::parse("extensions/папка/файл.txt").unwrap();
    assert_eq!(p2.segments().len(), 3);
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
