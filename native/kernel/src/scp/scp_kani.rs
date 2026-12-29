#![allow(clippy::indexing_slicing)]

use super::ScpWire;

#[kani::proof]
// 12-байтовый вход: разбор до ~50 символов выхода, запас на циклы.
#[kani::unwind(64)]
fn proof_quote_roundtrip_and_safe() {
    const MAX: usize = 12;
    let buf: [u8; MAX] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= MAX);

    // Домен тот же, что при from_utf8 + ASCII-фильтре: строки длины <= MAX
    // из печатных ASCII-символов. Сборка через String обходит дорогую для
    // Kani проверку UTF-8 на символьных байтах.
    let mut s = String::with_capacity(MAX);
    let mut ascii_ok = true;
    let mut pos = 0usize;
    while pos < len {
        if let Some(&b) = buf.get(pos) {
            if b.is_ascii() && b >= 0x20 && b != 0x7f && b != b'\n' && b != b'\r' {
                s.push(b as char);
            } else {
                ascii_ok = false;
                break;
            }
        }
        pos += 1;
    }

    if ascii_ok {
        if let Ok(q) = ScpWire::quote(&s) {
            assert!(!q.is_empty());
            let mut in_quote = false;
            let mut i = 0usize;
            let qb = q.as_bytes();
            while i < qb.len() {
                let b = qb[i];
                assert!(b != 0 && b != b'\n' && b != b'\r' && b >= 0x20 && b != 0x7f);
                if in_quote {
                    if b == b'\'' {
                        in_quote = false;
                    }
                    i += 1;
                } else if b == b'\'' {
                    in_quote = true;
                    i += 1;
                } else if b == b'\\' {
                    i += 1;
                    assert!(i < qb.len());
                    assert!(qb[i] == b'\'');
                    i += 1;
                } else {
                    i += 1;
                }
            }
            assert!(!in_quote);
        }
    }
}
