//! SHA-256 (sha2) и подписи Ed25519 (ed25519-dalek, verify_strict).

use std::path::Path;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::CryptoError;

const SHA_CHUNK: usize = 64 * 1024;

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let out = hasher.finalize();
    let mut s = String::with_capacity(64);
    for b in out {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

pub fn sha256_file_hex(path: &Path) -> Result<String, CryptoError> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| CryptoError::Io(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; SHA_CHUNK];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| CryptoError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let out = hasher.finalize();
    let mut s = String::with_capacity(64);
    for b in out {
        s.push_str(&format!("{b:02x}"));
    }
    Ok(s)
}

fn b64_decode(s: &str) -> Result<Vec<u8>, CryptoError> {
    B64.decode(s.trim()).map_err(|e| CryptoError::B64(e.to_string()))
}

fn b64_encode(data: &[u8]) -> String {
    B64.encode(data)
}

/// Генерирует пару ключей Ed25519; возвращает (private_b64, public_b64), ключи по 32 байта.
pub fn generate_ed25519_keypair_b64() -> (String, String) {
    let mut seed = [0u8; 32];
    crate::getrandom_fill(&mut seed);
    let sk = SigningKey::from_bytes(&seed);
    let public = sk.verifying_key();
    (b64_encode(&seed), b64_encode(public.as_bytes()))
}

/// Выводит публичный ключ из приватного (base64).
pub fn public_from_private_b64(private_b64: &str) -> Result<String, CryptoError> {
    let seed = b64_decode(private_b64)?;
    if seed.len() != 32 {
        return Err(CryptoError::InvalidKey("ожидалось 32 байта".into()));
    }
    let mut seed_arr = [0u8; 32];
    seed_arr.copy_from_slice(&seed);
    let sk = SigningKey::from_bytes(&seed_arr);
    Ok(b64_encode(sk.verifying_key().as_bytes()))
}

/// Подписывает сырые байты, возвращает подпись (64 байта) в base64.
pub fn sign_ed25519_b64(private_b64: &str, payload: &[u8]) -> Result<String, CryptoError> {
    let seed = b64_decode(private_b64)?;
    if seed.len() != 32 {
        return Err(CryptoError::InvalidKey(format!(
            "ожидалось 32 байта приватного ключа, получено {}",
            seed.len()
        )));
    }
    let mut seed_arr = [0u8; 32];
    seed_arr.copy_from_slice(&seed);
    let sk = SigningKey::from_bytes(&seed_arr);
    Ok(b64_encode(&sk.sign(payload).to_bytes()))
}

/// Строгая проверка подписи (verify_strict) сырых байтов.
pub fn verify_ed25519_b64(public_b64: &str, payload: &[u8], sig_b64: &str) -> Result<(), CryptoError> {
    let pk = b64_decode(public_b64)?;
    if pk.len() != 32 {
        return Err(CryptoError::InvalidKey(format!(
            "ожидалось 32 байта публичного ключа, получено {}",
            pk.len()
        )));
    }
    let mut pk_arr = [0u8; 32];
    pk_arr.copy_from_slice(&pk);
    let vk = VerifyingKey::from_bytes(&pk_arr).map_err(|e| CryptoError::InvalidKey(e.to_string()))?;
    let sig = b64_decode(sig_b64)?;
    if sig.len() != 64 {
        return Err(CryptoError::BadSignature);
    }
    let mut sig_arr = [0u8; 64];
    sig_arr.copy_from_slice(&sig);
    let signature = Signature::from_bytes(&sig_arr);
    vk.verify_strict(payload, &signature)
        .map_err(|_| CryptoError::BadSignature)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_reference() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sha256_file_matches_bytes() {
        let dir = std::env::temp_dir().join(format!("cc4_sha_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("blob.bin");
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        assert_eq!(sha256_file_hex(&p).unwrap(), sha256_hex(&data));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ed25519_sign_verify_roundtrip() {
        let (priv_b64, pub_b64) = generate_ed25519_keypair_b64();
        let payload = b"manifest-body-2026";
        let sig = sign_ed25519_b64(&priv_b64, payload).unwrap();
        assert!(verify_ed25519_b64(&pub_b64, payload, &sig).is_ok());
    }

    #[test]
    fn ed25519_tampered_payload_rejected() {
        let (priv_b64, pub_b64) = generate_ed25519_keypair_b64();
        let sig = sign_ed25519_b64(&priv_b64, b"original").unwrap();
        assert!(verify_ed25519_b64(&pub_b64, b"tampered", &sig).is_err());
    }

    #[test]
    fn ed25519_wrong_key_rejected() {
        let (priv_a, _) = generate_ed25519_keypair_b64();
        let (_, pub_b) = generate_ed25519_keypair_b64();
        let sig = sign_ed25519_b64(&priv_a, b"data").unwrap();
        assert!(verify_ed25519_b64(&pub_b, b"data", &sig).is_err());
    }

    #[test]
    fn ed25519_bad_key_length_rejected() {
        assert!(sign_ed25519_b64("AAAA", b"x").is_err());
        let (_, pub_b64) = generate_ed25519_keypair_b64();
        assert!(verify_ed25519_b64(&pub_b64, b"x", "AAAA").is_err());
    }
}
