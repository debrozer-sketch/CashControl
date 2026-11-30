//! Тесты DPAPI-пары (только Windows: вызовы crypt32).

use super::*;

#[test]
fn protect_unprotect_round_trip() {
    let data = "fernet-key-текст-123".as_bytes();
    let sealed = dpapi_protect(data, b"entropy").unwrap();
    assert!(!sealed.is_empty());
    assert_eq!(dpapi_unprotect(&sealed, b"entropy").as_deref(), Some(data));
}

#[test]
fn wrong_entropy_yields_none() {
    let sealed = dpapi_protect(b"secret", b"entropy-A").unwrap();
    assert!(dpapi_unprotect(&sealed, b"entropy-B").is_none());
}

#[test]
fn garbage_blob_yields_none() {
    assert!(dpapi_unprotect(&[1, 2, 3, 4], b"entropy").is_none());
    assert!(dpapi_unprotect(&[], b"entropy").is_none());
}

#[test]
fn large_blob_round_trip() {
    // 1 МБ: проверка BLOB-размера и копирования буфера.
    let data: Vec<u8> = (0..1_048_576).map(|i| (i % 251) as u8).collect();
    let sealed = dpapi_protect(&data, b"entropy").unwrap();
    assert_eq!(
        dpapi_unprotect(&sealed, b"entropy").as_deref(),
        Some(&data[..])
    );
}

/// Пустые данные: CryptProtectData принимает, unprotect возвращает пустое.
#[test]
fn empty_payload_round_trip() {
    let sealed = dpapi_protect(b"", b"entropy").unwrap();
    assert_eq!(dpapi_unprotect(&sealed, b"entropy"), Some(Vec::new()));
}
