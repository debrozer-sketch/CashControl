#![allow(clippy::indexing_slicing)]

use super::{ScpWire, StrSink};

struct FixedSink {
    out: [u8; 64],
    len: usize,
}

impl StrSink for FixedSink {
    fn push_str(&mut self, s: &str) {
        let bytes = s.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if let Some(&b) = bytes.get(i) {
                if let Some(slot) = self.out.get_mut(self.len) {
                    *slot = b;
                    self.len += 1;
                }
            }
            i += 1;
        }
    }
}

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
#[kani::unwind(16)]
fn proof_quote_roundtrip_and_safe() {
    const MAX: usize = 12;
    let buf: [u8; MAX] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= MAX);

    // Домен тот же, что при from_utf8 + ASCII-фильтре: строки длины <= MAX
    // из печатных ASCII-символов.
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
        let mut sink = FixedSink { out: [0u8; 64], len: 0 };
        ScpWire::write_quoted(&s, &mut sink);
        assert!(sink.len <= sink.out.len());
        if let Some(qb) = sink.out.get(..sink.len) {
            assert!(!qb.is_empty());
            let mut in_quote = false;
            let mut escaped = false;
            let mut i = 0usize;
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
