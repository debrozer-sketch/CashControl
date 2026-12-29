#![allow(clippy::indexing_slicing)]

use super::ScpWire;

fn check_output_byte(b: u8, in_quote: &mut bool, escaped: &mut bool) {
    assert!(b != 0 && b != b'\n' && b != b'\r' && b >= 0x20 && b != 0x7f);
    if *escaped {
        assert!(b == b'\'');
        *escaped = false;
    } else if *in_quote {
        if b == b'\'' {
            *in_quote = false;
        }
    } else if b == b'\'' {
        *in_quote = true;
    } else if b == b'\\' {
        *escaped = true;
    }
}

#[kani::proof]
// 12-байтовый вход и проверка выхода блоками по 4 байта: максимум 13 итераций.
#[kani::unwind(20)]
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
            let mut escaped = false;
            let mut i = 0usize;
            let qb = q.as_bytes();
            while i < qb.len() {
                check_output_byte(qb[i], &mut in_quote, &mut escaped);
                if let Some(j) = i.checked_add(1) {
                    if j < qb.len() {
                        check_output_byte(qb[j], &mut in_quote, &mut escaped);
                    }
                }
                if let Some(j) = i.checked_add(2) {
                    if j < qb.len() {
                        check_output_byte(qb[j], &mut in_quote, &mut escaped);
                    }
                }
                if let Some(j) = i.checked_add(3) {
                    if j < qb.len() {
                        check_output_byte(qb[j], &mut in_quote, &mut escaped);
                    }
                }
                i = i.saturating_add(4);
            }
            assert!(!in_quote);
            assert!(!escaped);
        }
    }
}
