#![allow(clippy::indexing_slicing)]

use super::numeric::decode_numeric;

#[kani::proof]
fn proof_decode_numeric_no_panic() {
    const MAX: usize = 32;
    let buf: [u8; MAX] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= MAX);
    let _ = decode_numeric(&buf[..len]);
}
