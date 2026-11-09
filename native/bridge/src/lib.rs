use pyo3::prelude::*;

#[pyfunction]
fn core_version() -> &'static str {
    cc_core::vnc::core_version()
}

#[pymodule]
fn cashcore(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(core_version, m)?)?;
    Ok(())
}
