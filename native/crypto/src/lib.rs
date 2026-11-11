//! DPAPI (CryptProtectData/CryptUnprotectData) — паритет с
//! core/security/dpapi.py в CashControl_3 (ctypes-реализация).
//!
//! Описание блоба всегда «CashControl»; энтропия приходит полной
//! (дефолт резолвит мост). Флаги 0 — как в _3; формат блоба
//! стандартный DPAPI, блобы взаимно читаемы с ctypes/win32crypt.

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
}

/// Описание блоба — «CashControl» в UTF-16 с завершающим нулём.
const DATA_DESCR: &[u16] = &utf16_null("CashControl");

const fn utf16_null(text: &str) -> [u16; 12] {
    // "CashControl" — 11 символов + нуль.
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

/// Запечатать данные DPAPI текущего пользователя.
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

/// Распаковать DPAPI-блоб. None — неверная энтропия/чужие данные/сбой
/// (паритет с _3: вызывающий код решает, что делать дальше).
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

/// Скопировать содержимое блоба и освободить буфер crypt32.
fn take_blob(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let out = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
        LocalFree(blob.pbData as HLOCAL);
        out
    }
}

pub mod fernet;

#[cfg(test)]
mod tests;
