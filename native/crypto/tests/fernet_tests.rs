//! Fernet (кусочек 9): паритет cryptography.fernet байт-в-байт.

use cc_crypto::fernet::{self, Fernet};

// Токены сгенерированы cryptography.fernet из venv (см. спеку).
const KEY: &str = "_1YZG5x-7qCmdXIx-0TGDtUSUQ5dtsnztqei3JeAmOk=";
const TOKEN: &str = "gAAAAABq8-A_amjockwl18p30hgkzfmAqwQYDxgrPC7NkmQTu5EL4_SIz6evX6_1ilILSwgnNyvm8sTVSVb64zY-XgHsJ8KTKrEz0Y3_QTGvlFpsWe1_nyI=";
const TOKEN_EMPTY: &str = "gAAAAABq8-A_yd2kI_KJqSqY4zRDWWSm9rd04zPljt6Y71iiuWlDic0Lb-aMoCjuHHgul3cet9U-mM-dGhI-YHaZnC7upWb44A==";
const TOKEN_LONG: &str = "gAAAAABq8-A_laSRcJj6r_VQuNSDCWmxjSda5yf69eEFasqSRIiIIji_qmrtD-rKFnlnji86sOrtmtbeLJK_HwFlyMsT2jGYhb2N3XVVaeCihb3_qUwyGnDgWQC2e1Xx0db_ZVEBDvqT";
const PLAIN: &str = "привет касса 123";

#[test]
fn decrypts_python_generated_token() {
    let f = Fernet::new(KEY).expect("ключ валиден");
    let plain = f.decrypt(TOKEN).expect("токен cryptography расшифрован");
    assert_eq!(String::from_utf8(plain).unwrap(), PLAIN);
}

#[test]
fn decrypts_empty_and_block_aligned_payloads() {
    let f = Fernet::new(KEY).expect("ключ валиден");
    assert_eq!(f.decrypt(TOKEN_EMPTY).unwrap(), b"");
    assert_eq!(f.decrypt(TOKEN_LONG).unwrap(), vec![b'x'; 32]);
}

#[test]
fn generated_token_starts_like_fernet() {
    let f = Fernet::new(KEY).unwrap();
    let token = f.encrypt("x".as_bytes());
    assert!(token.starts_with("gAAAAA"), "префикс версии+ts");
    assert!(token.ends_with('='), "паддинг как у cryptography");
}

#[test]
fn wrong_key_is_rejected() {
    let f = Fernet::new(fernet::generate_key().as_str()).unwrap();
    assert!(f.decrypt(TOKEN).is_err(), "чужой ключ не расшифровывает");
}

#[test]
fn corrupted_hmac_is_rejected() {
    let f = Fernet::new(KEY).unwrap();
    let mut chars: Vec<char> = TOKEN.chars().collect();
    // Последние символы токена — байты HMAC; один символ base64-алфавита
    // меняет до 6 бит хвоста.
    let last = chars.len() - 2;
    chars[last] = if chars[last] == 'A' { 'B' } else { 'A' };
    let broken: String = chars.into_iter().collect();
    assert!(f.decrypt(&broken).is_err(), "битый HMAC не проходит");
}

#[test]
fn roundtrip_unicode_and_edges() {
    let key = fernet::generate_key();
    let f = Fernet::new(key.as_str()).unwrap();
    for case in [
        "",
        "a",
        "пароль с пробелами и 'кавычками'",
        "🙂 emoji",
        &"y".repeat(1024),
    ] {
        let token = f.encrypt(case.as_bytes());
        assert_eq!(f.decrypt(&token).unwrap(), case.as_bytes(), "case: {case}");
    }
}

#[test]
fn generate_key_is_32_bytes_urlsafe_padded() {
    let k1 = fernet::generate_key();
    let k2 = fernet::generate_key();
    assert_ne!(k1, k2);
    let f1 = Fernet::new(k1.as_str()).unwrap();
    let f2 = Fernet::new(k2.as_str()).unwrap();
    let token = f1.encrypt("zz".as_bytes());
    assert!(f2.decrypt(&token).is_err());
    // 32 байта → 44 символа base64 с '=' (паритет cryptography).
    assert_eq!(k1.len(), 44);
    assert!(k1.ends_with('='));
}
