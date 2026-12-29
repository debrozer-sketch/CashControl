#![allow(clippy::indexing_slicing)]

use super::path::visit_segment_ranges;

#[kani::proof]
#[kani::unwind(24)]
fn proof_safe_rel_path_invariants() {
    const MAX: usize = 16;
    let buf: [u8; MAX] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= MAX);
    let input = &buf[..len];
    let mut count = 0usize;
    let checked = visit_segment_ranges(input, |seg| {
        assert!(!seg.is_empty());
        assert!(!matches!(seg, [b'.'] | [b'.', b'.']));
        assert!(!matches!(seg.last(), Some(b'.') | Some(b' ')));
        count = count.saturating_add(1);
    });
    if checked.is_ok() {
        assert!(count > 0);
    }
}
