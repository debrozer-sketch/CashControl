
use windows_sys::Win32::Foundation::{GetLastError, LocalFree, HLOCAL};
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
};

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("CryptProtectData failed: {0}")]
    Protect(u32),
    #[error("CryptUnprotectData failed: {0}")]
    Unprotect(u32),
    #[error("io error: {0}")]
    Io(String),
    #[error("invalid key: {0}")]
    InvalidKey(String),
    #[error("base64 error: {0}")]
    B64(String),
    #[error("signature verification failed")]
    BadSignature,
}

/// Криптостойкое заполнение буфера (RtlGenRandom, advapi32).
pub(crate) fn getrandom_fill(buf: &mut [u8]) {
    #[link(name = "advapi32")]
    extern "system" {
        fn SystemFunction036(random_buffer: *mut u8, random_buffer_length: u32) -> u8;
    }
    let mut off = 0;
    while off < buf.len() {
        let n = (buf.len() - off).min(u32::MAX as usize);
        let ok = unsafe { SystemFunction036(buf[off..].as_mut_ptr(), n as u32) };
        assert_eq!(ok, 1, "RtlGenRandom failed");
        off += n;
    }
}

const DATA_DESCR: &[u16] = &utf16_null("CashControl");

const fn utf16_null(text: &str) -> [u16; 12] {
        let mut out = [0u16; 12];
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        out[i] = bytes[i] as u16;
        i += 1;
    }
    out
}

fn blob_of(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    }
}

pub fn dpapi_protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let input = blob_of(data);
    let entropy_blob = blob_of(entropy);
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &input,
            DATA_DESCR.as_ptr(),
            &entropy_blob,
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(CryptoError::Protect(unsafe { GetLastError() }));
    }
    Ok(take_blob(output))
}

pub fn dpapi_unprotect(blob: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
    if blob.is_empty() {
        return None;
    }
    let input = blob_of(blob);
    let entropy_blob = blob_of(entropy);
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            &entropy_blob,
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        )
    };
    if ok == 0 {
        return None;
    }
    Some(take_blob(output))
}

fn take_blob(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let out = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
        LocalFree(blob.pbData as HLOCAL);
        out
    }
}

pub mod fernet;
pub mod keystore;
pub mod signing;

#[cfg(test)]
mod tests;
