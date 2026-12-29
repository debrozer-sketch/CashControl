
use cc_ssh::pty_decoder::PtyDecoder;

#[test]
fn plain_ascii_and_utf8_pass_through() {
    let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(b"hello\n"), "hello\n");
    assert_eq!(dec.push("привет".as_bytes()), "привет");
}

#[test]
fn utf8_tail_split_across_chunks() {
        let mut dec = PtyDecoder::default();
    let word = "привет".as_bytes();
    let (head, tail) = word.split_at(7);
    let first = dec.push(head);
    assert_eq!(first, "при");
    let second = dec.push(tail);
    assert_eq!(second, "вет");
}

#[test]
fn tail_flushed_on_close_as_cp1251() {
            let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(&[0xd0]), "");
    assert_eq!(dec.flush(), Some("Р".to_string()));
    assert_eq!(dec.flush(), None);
}

#[test]
fn invalid_sequence_falls_back_to_cp1251() {
            let mut dec = PtyDecoder::default();
    let out = dec.push(&[0xd1, 0xd0, 0xbe]);
    assert_eq!(out, "СРѕ");
}

#[test]
fn cp1251_fallback_after_ascii_prefix() {
        let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(b"ok\xff"), "okя");
}

#[test]
fn partial_accumulates_across_many_chunks() {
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
fn empty_push_is_noop() {
    let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(b""), "");
    assert_eq!(dec.flush(), None);
}

#[test]
fn single_byte_cp1251_parity_with_encoding_rs() {
    for byte in 0u8..=255 {
        let mut dec = PtyDecoder::default();
        let mut got = dec.push(&[byte]);
        if let Some(tail) = dec.flush() {
            got.push_str(&tail);
        }
        let raw = [byte];
        let (expected, _, _) = encoding_rs::WINDOWS_1251.decode(&raw);
        assert_eq!(got, expected, "byte 0x{byte:02X}");
    }
}
