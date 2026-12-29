use proptest::prelude::*;

use super::PtyDecoder;

proptest! {
    #[test]
    fn prop_utf8_split_at_any_chunk_size(text in any::<String>(), chunk in 1usize..=7) {
        let mut dec = PtyDecoder::default();
        let mut out = String::new();
        for part in text.as_bytes().chunks(chunk) {
            out.push_str(&dec.push(part));
        }
        prop_assert_eq!(out, text);
        prop_assert_eq!(dec.flush(), None);
    }

    #[test]
    fn prop_arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..=64)) {
        let mut dec = PtyDecoder::default();
        let mut out = String::new();
        for b in bytes {
            out.push_str(&dec.push(&[b]));
        }
        if let Some(tail) = dec.flush() {
            out.push_str(&tail);
        }
        let _ = out;
    }
}

#[test]
fn regress_plain_ascii_and_utf8_pass_through() {
    let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(b"hello\n"), "hello\n");
    assert_eq!(dec.push("привет".as_bytes()), "привет");
}

#[test]
fn regress_utf8_tail_split_across_chunks() {
    let mut dec = PtyDecoder::default();
    let word = "привет".as_bytes();
    let (head, tail) = word.split_at(7);
    assert_eq!(dec.push(head), "при");
    assert_eq!(dec.push(tail), "вет");
}

#[test]
fn regress_tail_flushed_on_close_as_cp1251() {
    let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(&[0xd0]), "");
    assert_eq!(dec.flush(), Some("Р".to_string()));
    assert_eq!(dec.flush(), None);
}

#[test]
fn regress_invalid_sequence_falls_back_to_cp1251() {
    let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(&[0xd1, 0xd0, 0xbe]), "СРѕ");
}

#[test]
fn regress_cp1251_fallback_after_ascii_prefix() {
    let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(b"ok\xff"), "okя");
}

#[test]
fn regress_partial_accumulates_across_many_chunks() {
    let mut dec = PtyDecoder::default();
    let emoji = "🚀".as_bytes();
    let mut out = String::new();
    for b in emoji {
        out += &dec.push(&[*b]);
    }
    assert_eq!(out, "🚀");
    assert_eq!(dec.flush(), None);
}

#[test]
fn regress_empty_push_is_noop() {
    let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(b""), "");
    assert_eq!(dec.flush(), None);
}

#[test]
fn regress_cp1251_high_table_matches_windows_1251() {
    let mut dec = PtyDecoder::default();
    let all: Vec<u8> = (0x80u8..=0xff).collect();
    let got = dec.push(&all);
    let expected: String = all.iter().map(|&b| super::decode_cp1251(&[b])).collect();
    assert_eq!(got, expected);
    assert_eq!(got.chars().count(), 128);
    assert_eq!(got.chars().nth(0x40).unwrap(), 'А');
    assert_eq!(got.chars().nth(0x50).unwrap(), 'Р');
    assert_eq!(got.chars().nth(0x70).unwrap(), 'р');
}
