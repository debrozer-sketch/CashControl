//! Мост PTY: PtySession ядра cc-ssh -> pyo3-класс cashcore.PtyBridge.
//!
//! open_pty — block_on в allow_threads (канал+PTY+shell); write/
//! resize/close — синхронные send в инбокс актёра, GUI-поток не
//! блокируется; poll — try_recv (модель QTimer виджета).

use std::sync::Arc;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use cc_ssh::pty::PtyError;
use cc_ssh::PtySession;
use crate::runtime;

fn pty_error(err: PtyError) -> PyErr {
    let tag = match err {
        PtyError::NotConnected => "pty_not_connected",
        PtyError::AlreadyOpen => "pty_already_open",
        PtyError::Aborted => "aborted",
        PtyError::Transport(_) => "transport",
    };
    PyRuntimeError::new_err(format!("{tag}: {err}"))
}

#[pyclass]
pub struct PtyBridge {
    inner: Arc<PtySession>,
}

#[pymethods]
impl PtyBridge {
    /// Ввод в терминал: синхронный send в инбокс актёра.
    fn write(&self, data: &[u8]) {
        self.inner.write(data);
    }

    /// Изменение размера PTY (cols, rows — ядро rows-first не хранит).
    fn resize(&self, cols: u32, rows: u32) {
        self.inner.resize(cols, rows);
    }

    /// Закрытие канала; после — write/resize no-op, poll None.
    fn close(&self) {
        self.inner.close();
    }

    /// Неблокирующее вычитывание одного события (poll-модель).
    fn poll(&self, py: Python<'_>) -> PyResult<Option<PyObject>> {
        let Some(event) = self.inner.poll() else {
            return Ok(None);
        };
        let dict = PyDict::new(py);
        match event {
            cc_ssh::PtyEvent::Data(text) => {
                dict.set_item("type", "pty_data")?;
                dict.set_item("text", text)?;
            }
            cc_ssh::PtyEvent::Closed { exit_code, reason } => {
                dict.set_item("type", "pty_closed")?;
                dict.set_item("exit_code", exit_code)?;
                dict.set_item("reason", reason)?;
            }
        }
        Ok(Some(dict.into_any().unbind()))
    }

    fn is_alive(&self) -> bool {
        self.inner.is_alive()
    }

    fn __repr__(&self) -> String {
        format!("PtyBridge(alive={})", self.inner.is_alive())
    }
}

/// Открыть PTY на подключённой сессии (block_on в allow_threads).
pub(crate) fn open_pty(
    inner: &Arc<cc_ssh::SshSession>,
    py: Python<'_>,
    cols: u32,
    rows: u32,
    term: &str,
) -> PyResult<PtyBridge> {
    let inner = inner.clone();
    let pty = py
        .allow_threads(|| {
            runtime()
                .block_on(inner.pty_open(cols, rows, term))
                .map_err(pty_error)
        })?;
    Ok(PtyBridge { inner: pty })
}
