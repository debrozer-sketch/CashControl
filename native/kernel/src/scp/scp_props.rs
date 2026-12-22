use proptest::prelude::*;

use super::{ScpError, ScpHeader, ScpWire};

fn unquote_posix_single(s: &str) -> Result<String, &'static str> {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while let Some(&ch) = b.get(i) {
        if ch == b'\'' {
            i += 1;
            while let Some(&c) = b.get(i) {
                if c == b'\'' {
                    break;
                }
                out.push(c);
                i += 1;
            }
            if i >= b.len() {
                return Err("unterminated");
            }
            i += 1;
        } else if ch == b'\\' {
            i += 1;
            let &escaped = b.get(i).ok_or("dangling escape")?;
            out.push(escaped);
            i += 1;
        } else {
            out.push(ch);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "not utf8")
}

proptest! {
    #[test]
    fn prop_parse_never_panics(s in any::<String>()) {
        let _ = ScpHeader::parse(&s);
    }

    #[test]
    fn prop_quote_roundtrip(s in any::<String>()) {
        prop_assume!(!s.chars().any(|c| c.is_control()));
        let q = ScpWire::quote(&s).unwrap();
        prop_assert_eq!(unquote_posix_single(&q).unwrap(), s);
    }

    #[test]
    fn prop_header_roundtrip(
        mode in 1u32..=0o7777,
        size in any::<u64>(),
        name in "[a-zA-Z0-9_.-]{1,20}",
    ) {
        prop_assume!(name != "." && name != "..");
        let line = format!("C{mode:04o} {size} {name}");
        let h = ScpHeader::parse(&line).unwrap();
        prop_assert_eq!(h.mode, mode);
        prop_assert_eq!(h.size, size);
        prop_assert_eq!(h.name.as_str(), name.as_str());
        prop_assert_eq!(ScpWire::put_command(mode, size, &name).unwrap(), line);
    }
}

#[test]
fn regress_quote_rejects_nul_and_newline() {
    assert_eq!(ScpWire::quote("a\0b"), Err(ScpError::Nul));
    assert_eq!(ScpWire::quote("a\nb"), Err(ScpError::Newline));
    assert_eq!(ScpWire::quote(""), Ok("''".into()));
    assert_eq!(ScpWire::quote("a'b"), Ok("'a'\\''b'".into()));
}

#[test]
fn regress_leading_dash_is_neutralized() {
    let cmd = ScpWire::sink_command("-rf", false).unwrap();
    assert_eq!(cmd, "scp -t ./-rf");
    let cmd2 = ScpWire::source_command("-f /tmp/x", false).unwrap();
    assert_eq!(cmd2, "scp -f './-f /tmp/x'");
}

#[test]
fn regress_header_rejects_traversal_and_controls() {
    for bad in [
        "C0644 1 ../evil",
        "C0644 1 /etc/passwd",
        "C0644 1 sub\\evil",
        "C0644 1 file\nC0644 99 evil",
        "C0644 1 file\0x",
        "C0644 1 file\x07",
        "C0644 1 ",
        "C0644 1 .",
        "C0644 1 ..",
        "+644 1 file",
        "C0644 +1 file",
        "C0000 1 file",
    ] {
        assert!(ScpHeader::parse(bad).is_err(), "должен быть отклонён: {bad:?}");
    }
}

#[test]
fn regress_cyrillic_name_is_accepted() {
    let line = "C0644 100 имя.txt";
    let h = ScpHeader::parse(line).unwrap();
    assert_eq!(h.mode, 0o644);
    assert_eq!(h.size, 100);
    assert_eq!(h.name, "имя.txt");
    assert_eq!(
        ScpWire::put_command(h.mode, h.size, &h.name).unwrap(),
        line
    );
}

#[test]
fn regress_padded_octal_mode_accepted() {
    let h = ScpHeader::parse("C00644 1 file").unwrap();
    assert_eq!(h.mode, 0o644);
    assert_eq!(h.name, "file");
    assert_eq!(
        ScpWire::put_command(0o644, 1, "file").unwrap(),
        "C0644 1 file"
    );
}

#[test]
fn regress_put_command_validation() {
    assert!(ScpWire::put_command(0o644, 1, "a\nb").is_err());
    assert!(ScpWire::put_command(0o644, 1, "").is_err());
    assert!(ScpWire::put_command(0, 1, "a").is_err());
    assert_eq!(ScpWire::put_command(0o644, 5, "a.bin").unwrap(), "C0644 5 a.bin");
}
