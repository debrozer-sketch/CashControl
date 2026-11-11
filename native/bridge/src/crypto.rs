//! Мост DPAPI: cc_crypto → pyo3-функции cashcore.
//!
//! Паритет с core/security/dpapi.py в _3: описание блоба «CashControl»,
//! дефолт энтропии b"CashControl.keystore.v1", unprotect возвращает
//! None вместо ошибки. Вызовы блокирующие (микросекунды) — под
//! allow_threads для единообразия с остальным мостом.

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyBytes;

const DEFAULT_ENTROPY: &[u8] = b"CashControl.keystore.v1";

fn entropy_of<'a>(entropy: Option<&'a Bound<'a, PyBytes>>) -> &'a [u8] {
    match entropy {
        Some(bytes) => bytes.as_bytes(),
        None => DEFAULT_ENTROPY,
    }
}

#[pyfunction]
#[pyo3(signature = (data, entropy=None))]
pub(crate) fn dpapi_protect<'a>(
    py: Python<'a>,
    data: &[u8],
    entropy: Option<&Bound<'a, PyBytes>>,
) -> PyResult<Bound<'a, PyBytes>> {
    let entropy = entropy_of(entropy);
    let sealed = py
        .allow_threads(|| cc_crypto::dpapi_protect(data, entropy))
        .map_err(|err| PyRuntimeError::new_err(err.to_string()))?;
    Ok(PyBytes::new(py, &sealed))
}

#[pyfunction]
#[pyo3(signature = (blob, entropy=None))]
pub(crate) fn dpapi_unprotect<'a>(
    py: Python<'a>,
    blob: &[u8],
    entropy: Option<&Bound<'a, PyBytes>>,
) -> Option<Bound<'a, PyBytes>> {
    let entropy = entropy_of(entropy);
    let opened = py.allow_threads(|| cc_crypto::dpapi_unprotect(blob, entropy))?;
    Some(PyBytes::new(py, &opened))
}

// --- Fernet (кусочек 9) ---

#[pyfunction]
pub(crate) fn fernet_generate_key(py: Python<'_>) -> PyResult<String> {
    py.allow_threads(|| Ok(cc_crypto::fernet::generate_key()))
}

#[pyfunction]
pub(crate) fn fernet_encrypt(
    py: Python<'_>,
    key: &str,
    plaintext: &str,
) -> PyResult<String> {
    let f = cc_crypto::fernet::Fernet::new(key)
        .map_err(|err| PyRuntimeError::new_err(err.to_string()))?;
    let token = py.allow_threads(|| f.encrypt(plaintext.as_bytes()));
    Ok(token)
}

#[pyfunction]
pub(crate) fn fernet_decrypt(
    py: Python<'_>,
    key: &str,
    token: &str,
) -> PyResult<String> {
    let f = cc_crypto::fernet::Fernet::new(key)
        .map_err(|err| PyRuntimeError::new_err(err.to_string()))?;
    let plain = py
        .allow_threads(|| f.decrypt(token))
        .map_err(|err| PyRuntimeError::new_err(err.to_string()))?;
    String::from_utf8(plain)
        .map_err(|err| PyRuntimeError::new_err("invalid_token: не utf-8"))
}

