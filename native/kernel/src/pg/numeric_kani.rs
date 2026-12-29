#![allow(clippy::indexing_slicing)]

use super::numeric::{CharSink, NumericView};

struct FixedSink {
    buf: [u8; 64],
    len: usize,
}

impl CharSink for FixedSink {
    fn push_char(&mut self, c: char) {
        if let Some(slot) = self.buf.get_mut(self.len) {
            *slot = c as u8;
            self.len += 1;
        }
    }
}

#[kani::proof]
#[kani::unwind(40)]
fn proof_parse_numeric_no_panic() {
    const MAX: usize = 64;
    let buf: [u8; MAX] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= MAX);
    let _ = NumericView::parse(&buf[..len]);
}

#[kani::proof]
#[kani::unwind(24)]
fn proof_format_numeric_bounded() {
    // 8 байт заголовка + до 4 разрядов по 2 байта.
    let mut buf = [0u8; 16];

    let negative: bool = kani::any();
    let sign: u16 = if negative { 0x4000 } else { 0x0000 };
    let nd: i16 = kani::any();
    kani::assume(nd >= 0 && nd <= 4);
    let weight: i16 = kani::any();
    kani::assume(weight >= -4 && weight <= 4);
    let dscale: i16 = kani::any();
    kani::assume(dscale >= 0 && dscale <= 8);

    buf[0..2].copy_from_slice(&nd.to_be_bytes());
    buf[2..4].copy_from_slice(&weight.to_be_bytes());
    buf[4..6].copy_from_slice(&sign.to_be_bytes());
    buf[6..8].copy_from_slice(&dscale.to_be_bytes());

    let nd_usize = nd as usize;
    let mut i = 0usize;
    while i < nd_usize {
        let digit: u16 = kani::any();
        kani::assume(digit <= 9999);
        let off = 8 + i * 2;
        if let Some(slot) = buf.get_mut(off..off + 2) {
            slot.copy_from_slice(&digit.to_be_bytes());
        }
        i += 1;
    }

    let end = 8 + 2 * nd_usize;
    if let Some(input) = buf.get(..end) {
        if let Ok(view) = NumericView::parse(input) {
            let mut sink = FixedSink { buf: [0u8; 64], len: 0 };
            let _ = view.write_body(&mut sink);
            assert!(sink.len <= sink.buf.len());
            assert!(sink.buf.iter().all(|&b| b == 0 || b.is_ascii_digit() || b == b'.'));
        }
    }
}
