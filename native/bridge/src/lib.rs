use pyo3::prelude::*;

mod crypto;
mod vnc;

#[pyfunction]
fn core_version() -> &'static str {
    cc_core::VERSION
}

#[pymodule]
fn cashcore(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(core_version, m)?)?;
    m.add_class::<vnc::VncSession>()?;
    m.add_function(wrap_pyfunction!(crypto::dpapi_protect, m)?)?;
    m.add_function(wrap_pyfunction!(crypto::dpapi_unprotect, m)?)?;
    Ok(())
}
