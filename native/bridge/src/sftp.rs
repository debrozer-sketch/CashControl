//! Мост SFTP: KernelSftp ядра cc-ssh -> pyo3-класс cashcore.SftpBridge.
//!
//! Метаданные-операции — block_on в allow_threads (одна RPC за раз,
//! RPC-Mutex ядра сериализует). Передачи — блокирующий вызов в
//! worker-потоке (asyncio.to_thread на стороне Python); прогресс
//! копится в очереди ядра, вычитывается poll_progress(); cancel()
//! ставит CancellationToken, не дожидаясь передачи.

use std::path::PathBuf;
use std::sync::Arc;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict};
use tokio_util::sync::CancellationToken;

use crate::runtime;
use cc_ssh::sftp::{KernelSftp, ProgressEvent, SftpError, TransferOptions};

fn sftp_error(err: SftpError) -> PyErr {
    // Теги ошибок — контракт фасада (sftp_not_found: ... и т.п.).
    // Display SftpError отдаёт короткие имена — префиксуем здесь,
    // чтобы все питоновские потребители сверялись с одним словарём.
    let tag = match &err {
        SftpError::NotConnected => "sftp_not_connected".to_string(),
        SftpError::AlreadyOpen => "sftp_already_open".to_string(),
        SftpError::NoSubsystem => "sftp_no_subsystem".to_string(),
        SftpError::Timeout => "sftp_timeout".to_string(),
        SftpError::Cancelled => "aborted".to_string(),
        SftpError::NotFound => "sftp_not_found".to_string(),
        SftpError::PermissionDenied => "sftp_permission".to_string(),
        SftpError::Protocol(detail) => format!("protocol: {detail}"),
        SftpError::Io(e) => format!("io: {e}"),
    };
    PyRuntimeError::new_err(tag)
}



fn tags_to_options(dict: &Bound<'_, PyDict>) -> TransferOptions {
    let flag = |name: &str| -> bool {
        dict.get_item(name)
            .ok()
            .flatten()
            .and_then(|v| v.extract::<bool>().ok())
            .unwrap_or(false)
    };
    TransferOptions {
        preserve_mtime: flag("preserve_mtime"),
        direct: flag("direct"),
    }
}

fn progress_to_dict(py: Python<'_>, event: &ProgressEvent) -> PyResult<PyObject> {
    let dict = PyDict::new(py);
    dict.set_item("transferred", event.transferred)?;
    dict.set_item("total", event.total)?;
    dict.set_item("done", event.done)?;
    dict.set_item("cancelled", event.cancelled)?;
    Ok(dict.into_any().unbind())
}

#[pyclass]
pub struct SftpBridge {
    inner: Arc<KernelSftp>,
}

#[pymethods]
impl SftpBridge {
    fn stat(&self, py: Python<'_>, path: &str) -> PyResult<PyObject> {
        let inner = self.inner.clone();
        let path = path.to_string();
        let meta = run(py, inner.stat(&path))?;
        let dict = PyDict::new(py);
        dict.set_item("size", meta.size)?;
        dict.set_item("mtime", meta.mtime)?;
        dict.set_item("permissions", meta.permissions)?;
        dict.set_item("is_dir", meta.is_dir())?;
        dict.set_item("is_symlink", meta.is_symlink())?;
        Ok(dict.into_any().unbind())
    }

    fn list_dir(&self, py: Python<'_>, path: &str) -> PyResult<Vec<PyObject>> {
        let inner = self.inner.clone();
        let path = path.to_string();
        let entries = run(py, inner.list_dir(&path))?;
        entries
            .iter()
            .map(|e| {
                let dict = PyDict::new(py);
                dict.set_item("name", &e.name)?;
                dict.set_item("size", e.size)?;
                dict.set_item("mtime", e.mtime)?;
                dict.set_item("permissions", e.permissions)?;
                dict.set_item("is_dir", e.is_dir)?;
                dict.set_item("is_symlink", e.is_symlink)?;
                Ok(dict.into_any().unbind())
            })
            .collect()
    }

    #[pyo3(signature = (path, mode = None))]
    fn mkdir(&self, py: Python<'_>, path: &str, mode: Option<u32>) -> PyResult<()> {
        let inner = self.inner.clone();
        let path = path.to_string();
        run(py, inner.mkdir(&path, mode))?;
        Ok(())
    }

    fn rmdir(&self, py: Python<'_>, path: &str) -> PyResult<()> {
        let inner = self.inner.clone();
        let path = path.to_string();
        run(py, inner.rmdir(&path))?;
        Ok(())
    }

    fn rename(&self, py: Python<'_>, old: &str, new: &str) -> PyResult<()> {
        let inner = self.inner.clone();
        let (old, new) = (old.to_string(), new.to_string());
        run(py, inner.rename(&old, &new))?;
        Ok(())
    }

    fn remove(&self, py: Python<'_>, path: &str) -> PyResult<()> {
        let inner = self.inner.clone();
        let path = path.to_string();
        run(py, inner.remove(&path))?;
        Ok(())
    }

    fn chmod(&self, py: Python<'_>, path: &str, mode: u32) -> PyResult<()> {
        let inner = self.inner.clone();
        let path = path.to_string();
        run(py, inner.chmod(&path, mode))?;
        Ok(())
    }

    #[pyo3(signature = (path, uid = None, gid = None))]
    fn chown(
        &self,
        py: Python<'_>,
        path: &str,
        uid: Option<u32>,
        gid: Option<u32>,
    ) -> PyResult<()> {
        let inner = self.inner.clone();
        let path = path.to_string();
        run(py, inner.chown(&path, uid, gid))?;
        Ok(())
    }

    #[pyo3(signature = (path, max_bytes = 10 * 1024 * 1024))]
    fn read_file<'py>(
        &self,
        py: Python<'py>,
        path: &str,
        max_bytes: u64,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let inner = self.inner.clone();
        let path = path.to_string();
        let data = run(py, inner.read_file(&path, max_bytes))?;
        Ok(PyBytes::new(py, &data))
    }

    #[pyo3(signature = (path, data, mode = None))]
    fn write_file_atomic(
        &self,
        py: Python<'_>,
        path: &str,
        data: &[u8],
        mode: Option<u32>,
    ) -> PyResult<()> {
        let inner = self.inner.clone();
        let path = path.to_string();
        let data = data.to_vec();
        run(py, inner.write_file_atomic(&path, data, mode))?;
        Ok(())
    }

    /// Загрузка файла: блокирует worker-поток до завершения; прогресс
    /// копится в очереди (poll_progress), отмена — cancel().
    #[pyo3(signature = (local, remote, options = None))]
    fn upload(
        &self,
        py: Python<'_>,
        local: PathBuf,
        remote: &str,
        options: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<()> {
        let inner = self.inner.clone();
        let remote = remote.to_string();
        let opts = options.map(tags_to_options).unwrap_or_default();
        run(py, inner.upload(&local, &remote, opts, CancellationToken::new()))?;
        Ok(())
    }

    fn download(&self, py: Python<'_>, remote: &str, local: PathBuf) -> PyResult<()> {
        let inner = self.inner.clone();
        let remote = remote.to_string();
        run(py, inner.download(&remote, &local, CancellationToken::new()))?;
        Ok(())
    }

    fn poll_progress(&self, py: Python<'_>) -> PyResult<Vec<PyObject>> {
        self.inner
            .drain_progress()
            .iter()
            .map(|e| progress_to_dict(py, e))
            .collect()
    }

    fn cancel(&self) {
        self.inner.cancel();
    }

    fn close(&self, py: Python<'_>) {
        let inner = self.inner.clone();
        py.allow_threads(|| inner.close());
    }

    fn __repr__(&self) -> String {
        "SftpBridge()".to_string()
    }
}

/// Открыть SFTP-сессию на подключённой сессии (block_on в allow_threads).
pub(crate) fn open_sftp(
    inner: &Arc<cc_ssh::SshSession>,
    py: Python<'_>,
) -> PyResult<SftpBridge> {
    let inner = inner.clone();
    let kernel = py
        .allow_threads(|| runtime().block_on(inner.sftp_open()).map_err(sftp_error))?;
    Ok(SftpBridge { inner: kernel })
}

/// block_on + GIL-отпускание + тегированная ошибка — общий хелпер.
/// Send-требование: allow_threads прокидывает Ungil на результат.
fn run<T: Send>(
    py: Python<'_>,
    fut: impl Future<Output = Result<T, SftpError>> + Send,
) -> PyResult<T> {
    py.allow_threads(|| runtime().block_on(fut)).map_err(sftp_error)
}

use std::future::Future;




