//! Мост DB: DbSession ядра cc-db -> pyo3-класс cashcore.DbSession.
//!
//! Урок куска 3: Arc-обёртка + interior mutability в ядре — методы
//! `&self`. Блокирующие вызовы (connect/execute) идут через
//! allow_threads + block_on: допустимы из to_thread. Пароли нигде
//! не всплывают (repr без них принципиально).

use std::sync::Arc;
use std::time::Duration;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;

use cc_db::{DbError, DbSession as KernelDbSession};
use crate::runtime;

fn db_error(err: DbError) -> PyErr {
    let tag = match err {
        DbError::AuthFailed { .. } => "auth_failed",
        DbError::ConnectTimeout { .. } => "connect_timeout",
        DbError::QueryTimeout => "query_timeout",
        DbError::Server(_) => "server",
        DbError::Closed(_) => "closed",
    };
    PyRuntimeError::new_err(format!("{tag}: {err}"))
}

/// Ячейка -> Python-значение (NULL -> None).
fn cell_to_py(py: Python<'_>, cell: cc_db::CellValue) -> PyObject {
    match cell {
        cc_db::CellValue::Null => py.None(),
        cc_db::CellValue::Bool(v) => v.into_py(py),
        cc_db::CellValue::Int(v) => v.into_py(py),
        cc_db::CellValue::Float(v) => v.into_py(py),
        cc_db::CellValue::Text(v) => v.into_py(py),
        cc_db::CellValue::Bytes(v) => v.into_py(py),
    }
}

#[pyclass]
pub struct DbSession {
    inner: Arc<KernelDbSession>,
    host: String,
    port: u16,
}

#[pymethods]
impl DbSession {
    #[new]
    #[pyo3(signature = (host, port = 5432, login = "postgres",
                        database = "cards", connect_timeout_s = 10.0,
                        query_timeout_s = 30.0))]
    fn new(
        host: &str,
        port: u16,
        login: &str,
        database: &str,
        connect_timeout_s: f64,
        query_timeout_s: f64,
    ) -> Self {
        Self {
            inner: Arc::new(KernelDbSession::new(
                host,
                port,
                login,
                database,
                Duration::from_secs_f64(connect_timeout_s),
                Duration::from_secs_f64(query_timeout_s),
            )),
            host: host.to_string(),
            port,
        }
    }

    /// Подключение с перебором паролей (28P01 — следующая попытка).
    /// Возвращает пароль, на котором вошли. Пароли принимает аргументом:
    /// их хранит фасад (PasswordManager), ядро держит их только в
    /// Zeroizing на время жизни сессии.
    fn connect(&self, py: Python<'_>, passwords: Vec<String>) -> PyResult<String> {
        let inner = self.inner.clone();
        py.allow_threads(|| {
            runtime()
                .block_on(inner.connect(&passwords))
                .map_err(db_error)
        })
    }

    /// Запрос без параметров (паритет callers v4: barcode_scanner,
    /// scales). Возвращает список строк-списков значений по индексу.
    fn execute(&self, py: Python<'_>, sql: &str) -> PyResult<PyObject> {
        let inner = self.inner.clone();
        let rows = py.allow_threads(|| {
            runtime()
                .block_on(inner.query(sql))
                .map_err(db_error)
        })?;
        let list = rows
            .into_iter()
            .map(|row| row.into_iter().map(|cell| cell_to_py(py, cell)).collect::<Vec<_>>())
            .collect::<Vec<_>>();
        Ok(list.into_py(py))
    }

    fn is_connected(&self) -> bool {
        self.inner.is_connected()
    }

    /// Пароль, на котором вошли (для PasswordManager.cache_success).
    #[getter]
    fn last_password(&self) -> Option<String> {
        self.inner.successful_password()
    }

    /// Мягкое закрытие (drop клиента). Идемпотентно.
    fn disconnect(&self, py: Python<'_>) -> PyResult<()> {
        let inner = self.inner.clone();
        py.allow_threads(|| runtime().block_on(inner.disconnect()));
        Ok(())
    }

    /// Жёсткий teardown паритета _3: у tokio-postgres эквивалентен
    /// disconnect (drop connection-таска). Оставлен в API для фасада.
    fn terminate(&self, py: Python<'_>) -> PyResult<()> {
        self.disconnect(py)
    }

    fn __repr__(&self) -> String {
        // Пароли в repr не попадают принципиально (сторож теста).
        format!(
            "DbSession(host={}, port={}, connected={})",
            self.host,
            self.port,
            self.inner.is_connected()
        )
    }
}
