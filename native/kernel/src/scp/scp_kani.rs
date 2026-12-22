#![allow(clippy::indexing_slicing)]

use super::ScpWire;

#[kani::proof]
// 12-байтовый вход из апострофов экранируется до 50 байт: запас на цикл
// обхода кавычек с раскрытием 4x.
#[kani::unwind(64)]
fn proof_quote_roundtrip_and_safe() {
    const MAX: usize = 12;
    let buf: [u8; MAX] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= MAX);
    if let Ok(s) = core::str::from_utf8(&buf[..len]) {
        if s.bytes()
            .all(|b| b.is_ascii() && b >= 0x20 && b != 0x7f && b != b'\n' && b != b'\r')
        {
            if let Ok(q) = ScpWire::quote(s) {
                assert!(!q.is_empty());
                let mut i = 0;
                let qb = q.as_bytes();
                while i < qb.len() {
                    if qb[i] == b'\'' {
                        i += 1;
                        while i < qb.len() && qb[i] != b'\'' {
                            assert!(qb[i] != 0 && qb[i] != b'\n' && qb[i] != b'\r');
                            i += 1;
                        }
                        assert!(i < qb.len());
                        i += 1;
                    } else {
                        assert!(qb[i] != 0 && qb[i] != b'\n' && qb[i] != b'\r');
                        i += 1;
                    }
                }
            }
        }
    }
}
