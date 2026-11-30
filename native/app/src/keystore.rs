//! Master key из .keystore и fernet-расшифровка паролей.
//!
//! Срез только читает: DPAPI-блоб (так пишет питон) или legacy plaintext.
//! OS-keyring (Linux) не портируем — на Windows его нет.

use cc_crypto::fernet::Fernet;

// Точная константа из src/cashcontrol/core/security/dpapi.py:19.
pub const ENTROPY: &[u8] = b"CashControl.keystore.v1";

pub fn load_master_key() -> Result<String, String> {
    let raw =
        std::fs::read(crate::paths::keystore_file()).map_err(|e| format!("keystore read: {e}"))?;
    if let Some(key) = cc_crypto::dpapi_unprotect(&raw, ENTROPY) {
        return validate(key);
    }
    // Legacy plaintext base64 (питон мигрировал бы, срез только читает).
    validate(raw)
}

fn validate(key: Vec<u8>) -> Result<String, String> {
    let key = String::from_utf8(key).map_err(|e| format!("key utf8: {e}"))?;
    Fernet::new(&key)
        .map(|_| key)
        .map_err(|e| format!("corrupt keystore: {e:?}"))
}

/// Загрузить master key; при первом запуске — создать и защитить DPAPI.
pub fn ensure_master_key() -> Result<String, String> {
    if std::fs::exists(crate::paths::keystore_file()).unwrap_or(false) {
        return load_master_key();
    }
    let key = cc_crypto::fernet::generate_key();
    let blob = cc_crypto::dpapi_protect(key.as_bytes(), ENTROPY)
        .map_err(|e| format!("dpapi: {e:?}"))?;
    std::fs::write(crate::paths::keystore_file(), &blob)
        .map_err(|e| format!("keystore write: {e}"))?;
    Ok(key)
}

pub fn encrypt_passwords(passwords: &[String], key: &str) -> Vec<String> {
    let Ok(f) = Fernet::new(key) else { return vec![] };
    passwords
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| f.encrypt(p.as_bytes()))
        .collect()
}

pub fn decrypt_passwords(tokens: &[String], key: &str) -> Vec<String> {
    let Ok(f) = Fernet::new(key) else {
        return vec![];
    };
    tokens
        .iter()
        .filter_map(|t| f.decrypt(t).ok().and_then(|b| String::from_utf8(b).ok()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_decrypt() {
        let key = cc_crypto::fernet::generate_key();
        let f = Fernet::new(&key).unwrap();
        let token = f.encrypt(b"secret-pass");
        let blob = cc_crypto::dpapi_protect(key.as_bytes(), ENTROPY).unwrap();
        assert_eq!(
            cc_crypto::dpapi_unprotect(&blob, ENTROPY).unwrap(),
            key.as_bytes()
        );
        assert_eq!(
            decrypt_passwords(&[token], &key),
            vec!["secret-pass".to_string()]
        );
    }

    #[test]
    fn encrypt_roundtrip() {
        let key = cc_crypto::fernet::generate_key();
        let enc = encrypt_passwords(&["a".into(), String::new(), "b".into()], &key);
        assert_eq!(enc.len(), 2);
        assert_eq!(decrypt_passwords(&enc, &key), vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn bad_token_skipped() {
        let key = cc_crypto::fernet::generate_key();
        assert!(decrypt_passwords(&["garbage".to_string()], &key).is_empty());
    }

    #[test]
    fn db_tokens_decrypt() {
        let key = load_master_key().expect("master key");
        let cfg = std::fs::read_to_string(crate::paths::config_file()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&cfg).unwrap();
        let tokens: Vec<String> = v["connection"]["db_passwords_encrypted"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().into())
            .collect();
        let got = decrypt_passwords(&tokens, &key);
        println!("db tokens: {} -> {}", tokens.len(), got.len());
        assert_eq!(got.len(), tokens.len());
    }

    #[test]
    #[ignore] // живой keystore машины разработчика
    fn real_keystore_decrypts() {
        let key = load_master_key().expect("master key");
        let cfg = std::fs::read_to_string(crate::paths::config_file()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&cfg).unwrap();
        let tokens: Vec<String> = v["connection"]["ssh_passwords_encrypted"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().into())
            .collect();
        assert!(!decrypt_passwords(&tokens, &key).is_empty());
    }
}
