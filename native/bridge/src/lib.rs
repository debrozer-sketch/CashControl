use pyo3::prelude::*;

mod vnc;

#[pyfunction]
fn core_version() -> &'static str {
    cc_core::VERSION
}

#[pymodule]
fn cashcore(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(core_version, m)?)?;
    m.add_class::<vnc::VncSession>()?;
    Ok(())
}
