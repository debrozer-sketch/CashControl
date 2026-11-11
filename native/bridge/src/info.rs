//! Мост info: чистые функции cc-info -> pyfunctions cashcore.
//!
//! Probe-скрипт и его разбор живут в ядре (источник истины для
//! секций os/cpu); psql read-half — отдельный модуль (задача 2).

use std::collections::HashMap;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use cc_info::batch;
use cc_info::probe;
use cc_info::probe::Probe;
use cc_info::psql;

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

/// Скрипт-батч HW-коллекторов (кусок 6): один exec вместо серии cat.
#[pyfunction]
pub(crate) fn info_build_hw_batch() -> String {
    batch::hw_script()
}

/// Разрез вывода батча по маркерам: ключ секции → текст (может быть
/// пустым — файл не найден на кассе).
#[pyfunction]
pub(crate) fn info_parse_hw_batch(
    stdout: &str,
) -> HashMap<&'static str, String> {
    batch::parse_sections(stdout)
}

/// Команда чтения свойства. Текст недопустимого ключа с repr
/// формирует Python-обёртка — здесь отказ без repr.
#[pyfunction]
pub(crate) fn psql_build_read_command(key: &str) -> PyResult<String> {
    psql::build_read_command(key).map_err(|_| PyValueError::new_err(psql::KEY_INVALID_ERROR))
}

/// Guard: None — команда прошла проверку только на чтение.
#[pyfunction]
pub(crate) fn psql_read_only_violation(command: &str) -> Option<String> {
    psql::read_only_violation(command)
}

/// Разбор результата: (значение, ошибка) — четыре разных исхода.
#[pyfunction]
#[allow(clippy::type_complexity)]
pub(crate) fn psql_interpret(
    exit_code: i64,
    stdout: &str,
    stderr: &str,
    key: &str,
) -> (Option<String>, Option<String>) {
    psql::interpret(exit_code, stdout, stderr, key)
}

/// Свести текст ошибки к одной строке (маркеры вырезаны, обрез 200).
#[pyfunction]
pub(crate) fn psql_clean_error(stderr: &str, exit_code: i64) -> String {
    psql::clean_error(stderr, exit_code)
}
