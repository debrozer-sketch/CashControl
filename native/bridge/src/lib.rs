use std::sync::OnceLock;

use pyo3::prelude::*;

mod crypto;
mod db;
mod info;
mod pty;
mod sftp;
mod ssh;
mod vnc;
mod vt100;

/// Глобальный ленивый multi-thread runtime: block_on допустим из
/// любого потока Python (кроме точек с вложенным GIL-диалогом — см.
/// bridge/src/ssh.rs).
pub(crate) fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

#[pyfunction]
fn core_version() -> &'static str {
    cc_core::VERSION
}

#[pymodule]
fn cashcore(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(core_version, m)?)?;
    m.add_class::<vnc::VncSession>()?;
    m.add_class::<ssh::SshSession>()?;
    m.add_class::<db::DbSession>()?;
    m.add_function(wrap_pyfunction!(info::info_build_probe, m)?)?;
    m.add_function(wrap_pyfunction!(info::info_parse_probe, m)?)?;
    m.add_function(wrap_pyfunction!(info::info_build_hw_batch, m)?)?;
    m.add_function(wrap_pyfunction!(info::info_parse_hw_batch, m)?)?;
    m.add_function(wrap_pyfunction!(info::psql_build_read_command, m)?)?;
    m.add_function(wrap_pyfunction!(info::psql_read_only_violation, m)?)?;
    m.add_function(wrap_pyfunction!(info::psql_interpret, m)?)?;
    m.add_function(wrap_pyfunction!(info::psql_clean_error, m)?)?;
    m.add_function(wrap_pyfunction!(crypto::dpapi_protect, m)?)?;
    m.add_function(wrap_pyfunction!(crypto::dpapi_unprotect, m)?)?;
    m.add_function(wrap_pyfunction!(crypto::fernet_generate_key, m)?)?;
    m.add_function(wrap_pyfunction!(crypto::fernet_encrypt, m)?)?;
    m.add_function(wrap_pyfunction!(crypto::fernet_decrypt, m)?)?;
    m.add_class::<vt100::Vt100>()?;
    Ok(())
}

