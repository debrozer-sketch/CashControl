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

/// Ячейка -> Python-значение (NULL -> None). Дата/время/numeric —
/// строки в формате `str()` python-объектов (psycopg2 возвращал
/// datetime/date/Decimal — текстовое представление совпадает), JSON —
/// распарсенный dict/list.
fn cell_to_py(py: Python<'_>, cell: cc_db::CellValue) -> PyObject {
    use chrono::Timelike;
    match cell {
        cc_db::CellValue::Null => py.None(),
        cc_db::CellValue::Bool(v) => v.into_py(py),
        cc_db::CellValue::Int(v) => v.into_py(py),
        cc_db::CellValue::Float(v) => v.into_py(py),
        cc_db::CellValue::Text(v) => v.into_py(py),
        cc_db::CellValue::Bytes(v) => v.into_py(py),
        cc_db::CellValue::Decimal(v) => v.into_py(py),
        cc_db::CellValue::Date(d) => d.format("%Y-%m-%d").to_string().into_py(py),
        cc_db::CellValue::Time(t) => {
            let us = t.nanosecond() / 1000;
            let s = if us == 0 {
                t.format("%H:%M:%S").to_string()
            } else {
                format!("{}.{:06}", t.format("%H:%M:%S"), us)
            };
            s.into_py(py)
        }
        cc_db::CellValue::Timestamp(dt) => {
            let us = dt.nanosecond() / 1000;
            let s = if us == 0 {
                dt.format("%Y-%m-%d %H:%M:%S").to_string()
            } else {
                format!("{}.{:06}", dt.format("%Y-%m-%d %H:%M:%S"), us)
            };
            s.into_py(py)
        }
        cc_db::CellValue::Json(v) => match py
            .import("json")
            .and_then(|m| m.call_method1("loads", (v.to_string(),)))
        {
            Ok(obj) => obj.into(),
            Err(_) => v.to_string().into_py(py),
        },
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

    /// Запрос с именами колонок (db_viewer, кусок 7): dict с
    /// "columns" (список имён) и "rows" (списки значений по индексу).
    /// Параметры — строки (None → NULL); типизация — явными кастами
    /// в SQL (`($1::text)::int8`, составляет Python-сторона).
    #[pyo3(signature = (sql, params = None))]
    fn query_full(&self, py: Python<'_>, sql: &str, params: Option<Vec<Option<String>>>) -> PyResult<PyObject> {
        let inner = self.inner.clone();
        let full = py.allow_threads(|| {
            runtime()
                .block_on(inner.query_full(sql, &params.unwrap_or_default()))
                .map_err(db_error)
        })?;
        let result = pyo3::types::PyDict::new(py);
        result.set_item("columns", full.columns)?;
        result.set_item("affected", full.affected)?;
        let rows: Vec<Vec<PyObject>> = full
            .rows
            .into_iter()
            .map(|row| row.into_iter().map(|cell| cell_to_py(py, cell)).collect())
            .collect();
        result.set_item("rows", rows)?;
        Ok(result.into_any().unbind())
    }

    /// Параметризованная запись: rows affected.
    #[pyo3(signature = (sql, params = None))]
    fn execute_params(
        &self,
        py: Python<'_>,
        sql: &str,
        params: Option<Vec<Option<String>>>,
    ) -> PyResult<u64> {
        let inner = self.inner.clone();
        py.allow_threads(|| {
            runtime()
                .block_on(inner.execute_params(sql, &params.unwrap_or_default()))
                .map_err(db_error)
        })
    }

    /// Multi-statement скрипт (BEGIN; ...; COMMIT;) без параметров.
    fn batch_execute(&self, py: Python<'_>, sql: &str) -> PyResult<()> {
        let inner = self.inner.clone();
        py.allow_threads(|| {
            runtime()
                .block_on(inner.batch_execute(sql))
                .map_err(db_error)
        })
    }

    /// Ручная отмена текущего запроса (worker.cancel viewer'а).
    fn cancel(&self, py: Python<'_>) -> PyResult<()> {
        let inner = self.inner.clone();
        py.allow_threads(|| {
            runtime()
                .block_on(inner.cancel_running())
                .map_err(db_error)
        })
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
