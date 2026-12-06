//! Единая работа с data/.keystore (Fernet-ключ под DPAPI) и паролями settings.json.

use std::path::Path;

use zeroize::{Zeroize, Zeroizing};

use crate::fernet::Fernet;
use crate::{dpapi_protect, dpapi_unprotect, CryptoError};

/// Entropy DPAPI для мастер-ключа хранилища. Единственный источник истины.
pub const KEYSTORE_ENTROPY: &[u8] = b"CashControl.keystore.v1";

fn keystore_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join(".keystore")
}

/// Читает ключ из .keystore. Отсутствие файла — Ok(None); битый ключ — Err.
pub fn load_fernet_readonly(data_dir: &Path) -> Result<Option<Fernet>, CryptoError> {
    let ks_path = keystore_path(data_dir);
    if !ks_path.is_file() {
        return Ok(None);
    }
    let raw = std::fs::read(&ks_path).map_err(|e| CryptoError::Io(e.to_string()))?;
    let key_bytes = dpapi_unprotect(&raw, KEYSTORE_ENTROPY).unwrap_or(raw);
    let key = String::from_utf8(key_bytes)
        .map_err(|e| CryptoError::InvalidKey(format!("keystore utf8: {e}")))?;
    Fernet::new(key.trim())
        .map(Some)
        .map_err(|e| CryptoError::InvalidKey(format!("corrupt keystore: {e:?}")))
}

/// Читает ключ или создаёт новый (generate_key → dpapi_protect → атомарная запись).
pub fn load_or_create_fernet(data_dir: &Path) -> Result<Fernet, CryptoError> {
    if let Some(f) = load_fernet_readonly(data_dir)? {
        return Ok(f);
    }
    let key = crate::fernet::generate_key();
    let blob = dpapi_protect(key.as_bytes(), KEYSTORE_ENTROPY)?;
    let ks_path = keystore_path(data_dir);
    if let Some(parent) = ks_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| CryptoError::Io(e.to_string()))?;
    }
    let tmp = ks_path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, &blob).map_err(|e| CryptoError::Io(e.to_string()))?;
    if let Err(e) = std::fs::rename(&tmp, &ks_path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(CryptoError::Io(e.to_string()));
    }
    Fernet::new(&key).map_err(|e| CryptoError::InvalidKey(format!("{e:?}")))
}

fn read_settings_value(data_dir: &Path) -> serde_json::Value {
    let settings_path = data_dir.join("settings.json");
    std::fs::read_to_string(settings_path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .unwrap_or_default()
}

/// Расшифровывает список Fernet-токенов из `connection.<field>` settings.json.
/// Промежуточные байты затираются (Zeroizing); пустые пароли пропускаются.
pub fn decrypt_passwords_field(
    data_dir: &Path,
    field: &str,
) -> Result<Vec<Zeroizing<String>>, CryptoError> {
    let Some(f) = load_fernet_readonly(data_dir)? else {
        return Ok(Vec::new());
    };
    let root = read_settings_value(data_dir);
    let Some(tokens) = root
        .get("connection")
        .and_then(|c| c.get(field))
        .and_then(|v| v.as_array())
    else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for tok in tokens {
        let Some(tok) = tok.as_str() else { continue };
        // Битый токен пропускается (совместимо со старым поведением), остальные читаются.
        let Ok(mut plain) = f.decrypt(tok) else { continue };
        if let Ok(s) = String::from_utf8(plain.clone()) {
            if !s.is_empty() {
                out.push(Zeroizing::new(s));
            }
        }
        plain.zeroize();
    }
    Ok(out)
}

/// Шифрует список паролей текущим ключом keystore (создавая его при необходимости).
pub fn encrypt_passwords(data_dir: &Path, passwords: &[String]) -> Result<Vec<String>, CryptoError> {
    let f = load_or_create_fernet(data_dir)?;
    Ok(passwords
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| f.encrypt(s.as_bytes()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("cc4_ks_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn write_settings(dir: &Path, fields: &[(&str, &[String])]) {
        let mut conn = serde_json::Map::new();
        for (field, tokens) in fields {
            conn.insert(
                field.to_string(),
                serde_json::Value::Array(tokens.iter().map(|t| t.clone().into()).collect()),
            );
        }
        let root = serde_json::json!({ "connection": conn });
        std::fs::write(
            dir.join("settings.json"),
            serde_json::to_string_pretty(&root).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn roundtrip_and_field_isolation() {
        let dir = temp_dir("rt");
        let f = load_or_create_fernet(&dir).unwrap();
        let ssh: Vec<String> = ["pass1".to_string(), "pass2".to_string()]
            .iter()
            .map(|p| f.encrypt(p.as_bytes()))
            .collect();
        let db: Vec<String> = vec![f.encrypt(b"dbpass".as_slice())];
        write_settings(
            &dir,
            &[
                ("ssh_passwords_encrypted", ssh.as_slice()),
                ("db_passwords_encrypted", db.as_slice()),
            ],
        );

        let got = decrypt_passwords_field(&dir, "ssh_passwords_encrypted").unwrap();
        assert_eq!(
            got.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            vec!["pass1", "pass2"]
        );
        let got_db = decrypt_passwords_field(&dir, "db_passwords_encrypted").unwrap();
        assert_eq!(got_db[0].as_str(), "dbpass");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_keystore_returns_none_and_empty_passwords() {
        let dir = temp_dir("missing");
        assert!(load_fernet_readonly(&dir).unwrap().is_none());
        assert!(decrypt_passwords_field(&dir, "ssh_passwords_encrypted")
            .unwrap()
            .is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_scheme_key_is_readable() {
        // Ключ, записанный старым кодом (generate_key + dpapi_protect), читается новым.
        let dir = temp_dir("legacy");
        let key = crate::fernet::generate_key();
        let blob = dpapi_protect(key.as_bytes(), KEYSTORE_ENTROPY).unwrap();
        std::fs::write(dir.join(".keystore"), blob).unwrap();
        let f = load_fernet_readonly(&dir).unwrap().expect("key");
        let tok = f.encrypt(b"old-scheme");
        write_settings(&dir, &[("ssh_passwords_encrypted", &[tok])]);
        let got = decrypt_passwords_field(&dir, "ssh_passwords_encrypted").unwrap();
        assert_eq!(got[0].as_str(), "old-scheme");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn encrypt_uses_existing_keystore() {
        let dir = temp_dir("enc");
        let f = load_or_create_fernet(&dir).unwrap();
        let enc = encrypt_passwords(&dir, &["a".into(), String::new(), "b".into()]).unwrap();
        assert_eq!(enc.len(), 2);
        assert_eq!(f.decrypt(&enc[0]).unwrap(), b"a");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
