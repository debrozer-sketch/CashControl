//! Мост info: чистые функции cc-info -> pyfunctions cashcore.
//!
//! Probe-скрипт и его разбор живут в ядре (источник истины для
//! секций os/cpu); psql read-half — отдельный модуль (задача 2).

use std::collections::HashMap;

use pyo3::prelude::*;

use cc_info::probe;
use cc_info::probe::Probe;

#[pyfunction]
pub(crate) fn info_build_probe() -> String {
    probe::script()
}

/// Разбор вывода probe: None-поля — PyNone, секция не валится целиком.
#[pyfunction]
pub(crate) fn info_parse_probe(
    stdout: &str,
) -> HashMap<&'static str, Option<String>> {
    let Probe {
        kernel,
        architecture,
        hostname,
        os_type,
        os_version,
        cpu_model,
        cpu_cores,
    } = probe::parse(stdout);
    HashMap::from([
        ("kernel", kernel),
        ("architecture", architecture),
        ("hostname", hostname),
        ("os_type", os_type),
        ("os_version", os_version),
        ("cpu_model", cpu_model),
        ("cpu_cores", cpu_cores),
    ])
}
