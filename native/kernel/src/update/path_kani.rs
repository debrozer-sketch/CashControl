#![allow(clippy::indexing_slicing)]

use super::path::SafeRelPath;

#[kani::proof]
#[kani::unwind(24)]
fn proof_safe_rel_path_invariants() {
    const MAX: usize = 16;
    let buf: [u8; MAX] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= MAX);
    if let Ok(s) = core::str::from_utf8(&buf[..len]) {
        if let Ok(p) = SafeRelPath::parse(s) {
            assert!(!p.segments().is_empty());
            for seg in p.segments() {
                let b = seg.as_bytes();
                assert!(!b.is_empty());
                assert!(!matches!(b, [b'.'] | [b'.', b'.']));
                assert!(!matches!(b.last(), Some(b'.') | Some(b' ')));
            }
        }
    }
}
