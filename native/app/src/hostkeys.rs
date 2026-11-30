//! Fingerprints из known_hosts в формате WinSCP /hostkey
//! (паритет core/security/external_tools.py).

use base64::Engine;
use sha2::{Digest, Sha256};

fn read_ssh_string(buf: &[u8], offset: usize) -> Option<(&[u8], usize)> {
    if offset + 4 > buf.len() {
        return None;
    }
    let len = u32::from_be_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ]) as usize;
    let end = offset + 4 + len;
    if end > buf.len() {
        return None;
    }
    Some((&buf[offset + 4..end], end))
}

fn key_bits(blob: &[u8]) -> Option<u32> {
    // ed25519 считается WinSCP (наследник PuTTY) за 255 бит.
    let (algo, off) = read_ssh_string(blob, 0)?;
    match std::str::from_utf8(algo).ok()? {
        "ssh-rsa" => {
            let (_e, off) = read_ssh_string(blob, off)?;
            let (n, _) = read_ssh_string(blob, off)?;
            // bit_length: ведущие нули пропускаем, старший байт — по его
            // числу значащих бит (int.from_bytes(n,"big").bit_length()).
            let first = n.iter().position(|&b| b != 0)?;
            Some(((n.len() - first - 1) * 8 + (8 - n[first].leading_zeros() as usize)) as u32)
        }
        "ssh-ed25519" => Some(255),
        "ecdsa-sha2-nistp256" => Some(256),
        "ecdsa-sha2-nistp384" => Some(384),
        "ecdsa-sha2-nistp521" => Some(521),
        _ => {
            let (k, _) = read_ssh_string(blob, off)?;
            Some((k.len() * 8) as u32)
        }
    }
}

/// Одна строка known_hosts → "algo bits digest" или None (повреждённые,
/// |1|-хеши и т.п. пропускаются).
pub fn fingerprint_entry(line: &str) -> Option<String> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 3 || parts[0].starts_with("|1|") {
        return None;
    }
    let (algo, blob_b64) = (parts[1], parts[2]);
    let blob = base64::engine::general_purpose::STANDARD
        .decode(blob_b64)
        .ok()?;
    let (wire_algo, _) = read_ssh_string(&blob, 0)?;
    if std::str::from_utf8(wire_algo).ok()? != algo {
        return None;
    }
    let bits = key_bits(&blob)?;
    let dg = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&blob));
    Some(format!("{algo} {bits} {}", dg.trim_end_matches('=')))
}

/// Все fingerprints хоста (строки дописываются, ротация сохраняет старые).
pub fn read_host_fingerprints(path: &std::path::Path, host_expr: &str) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return vec![];
    };
    text.lines()
        .filter(|l| l.split_whitespace().next() == Some(host_expr))
        .filter_map(fingerprint_entry)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as B64;

    #[test]
    fn ed25519_fingerprint() {
        // Синтетический блоб: имя алгоритма + 32-байтный ключ.
        let mut blob = vec![0u8; 4 + 11 + 4 + 32];
        blob[3] = 11;
        blob[4..15].copy_from_slice(b"ssh-ed25519");
        let off = 15;
        blob[off + 3] = 32;
        for (i, b) in (off + 4..off + 36).enumerate() {
            blob[b] = i as u8;
        }
        let b64 = B64.encode(&blob);
        let line = format!("172.18.105.97 ssh-ed25519 {b64}");
        let fp = fingerprint_entry(&line).unwrap();
        assert_eq!(
            fp,
            format!(
                "ssh-ed25519 255 {}",
                B64.encode(Sha256::digest(&blob)).trim_end_matches('=')
            )
        );
    }

    #[test]
    fn skips_garbage() {
        assert!(fingerprint_entry("|1|abc def ghi ssh-ed25519 AAAA").is_none());
        assert!(fingerprint_entry("host ssh-ed25519 notbase64!!").is_none());
        assert!(fingerprint_entry("host").is_none());
    }
}
