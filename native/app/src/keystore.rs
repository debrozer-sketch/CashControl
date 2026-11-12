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
    fn bad_token_skipped() {
        let key = cc_crypto::fernet::generate_key();
        assert!(decrypt_passwords(&["garbage".to_string()], &key).is_empty());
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
