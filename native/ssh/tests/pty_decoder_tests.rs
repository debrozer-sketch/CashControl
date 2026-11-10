//! Юнит-тесты декодера PTY: байт-паритет core/pty.py::_decode.

use cc_ssh::pty_decoder::PtyDecoder;

#[test]
fn plain_ascii_and_utf8_pass_through() {
    let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(b"hello\n"), "hello\n");
    assert_eq!(dec.push("привет".as_bytes()), "привет");
}

#[test]
fn utf8_tail_split_across_chunks() {
    // 2-байтовая кириллица (0xd0 0xb5) разорвана границей чанка.
    let mut dec = PtyDecoder::default();
    let word = "привет".as_bytes(); // 12 байт, все пары 0xd0/0xd1 + 0x8x-0xbf
    let (head, tail) = word.split_at(7); // разрыв внутри буквы
    let first = dec.push(head);
    assert_eq!(first, "при");
    let second = dec.push(tail);
    assert_eq!(second, "вет");
}

#[test]
fn tail_flushed_on_close_as_cp1251() {
    // Недоконченный multibyte на закрытии — флаш cp1251 (улучшение:
    // PtyStream терял хвост). 0xd0 в cp1251 — 'Р'.
    let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(&[0xd0]), "");
    assert_eq!(dec.flush(), Some("Р".to_string()));
    assert_eq!(dec.flush(), None);
}

#[test]
fn invalid_sequence_falls_back_to_cp1251() {
    // 0xd1 0xd0 0xbe — invalid utf-8 (0xd0 не continuation) → cp1251:
    // 0xd1='С', 0xd0='Р', 0xbe='ѕ' — как в Python cp1251-with-replace.
    let mut dec = PtyDecoder::default();
    let out = dec.push(&[0xd1, 0xd0, 0xbe]);
    assert_eq!(out, "СРѕ");
}

#[test]
fn cp1251_fallback_after_ascii_prefix() {
    // 0xff не валиден в utf-8, в cp1251 — 'я'.
    let mut dec = PtyDecoder::default();
    assert_eq!(dec.push(b"ok\xff"), "okя");
}

#[test]
fn partial_accumulates_across_many_chunks() {
    // Четырёхбайтовый эмодзи по одному байту на чанк.
    let mut dec = PtyDecoder::default();
    let emoji = "🚀".as_bytes(); // 4 байта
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
