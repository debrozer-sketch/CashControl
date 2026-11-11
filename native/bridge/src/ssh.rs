//! Мост SSH: SshSession ядра cc-ssh -> pyo3-класс cashcore.SshSession.
//!
//! Модель — polling-очередь событий (как VNC): GUI вычитывает poll()
//! из своего цикла. Исключение — диалог TOFU: врата вызывают
//! Python-колбэк синхронно (block_on идёт на главном потоке, GIL
//! отпущен через allow_threads, диалог крутит вложенный цикл Qt —
//! паритет hostkey_confirm из _3). Поэтому connect зовут только с
//! главного потока; execute допустим из to_thread.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use cc_ssh::{
    EventBus, GateVerdict, HostKeyDecision, HostKeyGate, SshError, SshEvent,
    SshSession as KernelSshSession,
};
use crate::runtime;

/// Врата TOFU: ждут решения от Python-колбэка; без колбэка —
/// автодоверие первого контакта и отказ при смене (headless-фолбэк _3).
struct BridgeGate {
    handler: Arc<Mutex<Option<PyObject>>>,
}

#[async_trait]
impl HostKeyGate for BridgeGate {
    async fn decide(
        &self,
        decision: HostKeyDecision,
        expected: Option<String>,
        algorithm: String,
        bits: u32,
        actual: String,
    ) -> GateVerdict {
        let fallback = match decision {
            HostKeyDecision::Mismatch => GateVerdict::Reject,
            _ => GateVerdict::Accept,
        };
        let decision_str = match decision {
            HostKeyDecision::FirstUse => "first",
            HostKeyDecision::Mismatch => "changed",
            HostKeyDecision::Trusted => "trusted",
        };
        let verdict = Python::with_gil(|py| {
            let guard = self.handler.lock().unwrap();
            let Some(handler) = guard.as_ref() else {
                return fallback;
            };
            handler
                .call1(
                    py,
                    (
                        decision_str,
                        expected,
                        algorithm,
                        bits,
                        actual,
                    ),
                )
                .and_then(|res| res.extract::<(bool, bool)>(py))
                .map(|(accepted, forget)| match (accepted, forget) {
                    (true, true) => GateVerdict::ForgetAndAccept,
                    (true, false) => GateVerdict::Accept,
                    _ => GateVerdict::Reject,
                })
                .unwrap_or(GateVerdict::Reject)
        });
        verdict
    }
}

fn ssh_error(err: SshError) -> PyErr {
    match err {
        SshError::HostKeyMismatch { .. } => {
            PyRuntimeError::new_err(format!("host_key_mismatch: {err}"))
        }
        SshError::AuthFailed { .. } => {
            PyRuntimeError::new_err(format!("auth_failed: {err}"))
        }
        SshError::ConnectTimeout { .. } => {
            PyRuntimeError::new_err(format!("connect_timeout: {err}"))
        }
        SshError::CommandTimeout => {
            PyRuntimeError::new_err(format!("command_timeout: {err}"))
        }
        SshError::Disconnected(reason) => {
            PyRuntimeError::new_err(format!("disconnected: {reason}"))
        }
        SshError::Transport(text) => PyRuntimeError::new_err(format!("transport: {text}")),
    }
}

fn event_to_dict(py: Python<'_>, event: SshEvent) -> PyResult<Bound<'_, PyDict>> {
    let dict = PyDict::new(py);
    match event {
        SshEvent::HostKey {
            decision,
            expected_fingerprint,
            algorithm,
            bits,
            actual_fingerprint,
        } => {
            dict.set_item("type", "host_key")?;
            dict.set_item(
                "decision",
                match decision {
                    HostKeyDecision::FirstUse => "first",
                    HostKeyDecision::Mismatch => "changed",
                    HostKeyDecision::Trusted => "trusted",
                },
            )?;
            dict.set_item("expected_fingerprint", expected_fingerprint)?;
            dict.set_item("algorithm", algorithm)?;
            dict.set_item("bits", bits)?;
            dict.set_item("fingerprint", actual_fingerprint)?;
        }
        SshEvent::StreamLine { id, line } => {
            dict.set_item("type", "stream_line")?;
            dict.set_item("id", id)?;
            dict.set_item("line", line)?;
        }
        SshEvent::StreamEnd {
            id,
            exit_code,
            stderr,
        } => {
            dict.set_item("type", "stream_end")?;
            dict.set_item("id", id)?;
            dict.set_item("exit_code", exit_code)?;
            dict.set_item("stderr", stderr)?;
        }
        SshEvent::Disconnected { reason } => {
            dict.set_item("type", "disconnected")?;
            dict.set_item("reason", reason)?;
        }
    }
    Ok(dict)
}

#[pyclass]
pub struct SshSession {
    inner: Arc<KernelSshSession>,
    gate: Arc<BridgeGate>,
    events: EventBus,
    rx: Arc<Mutex<tokio::sync::mpsc::Receiver<SshEvent>>>,
    host: String,
    port: u16,
}

impl SshSession {
    /// Доступ ядра для pty-моста (pty.rs::open_pty).
    pub(crate) fn clone_inner(&self) -> Arc<KernelSshSession> {
        self.inner.clone()
    }
}

#[pymethods]
impl SshSession {
    #[new]
    #[pyo3(signature = (host, known_hosts_path, port = 22, username = "tc",
                        connect_timeout_s = 15.0, exec_timeout_s = 30.0,
                        channel_limit = 4, keepalive_s = 15.0,
                        keepalive_max = 3, auth_pause_ms = 300))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        host: &str,
        known_hosts_path: &str,
        port: u16,
        username: &str,
        connect_timeout_s: f64,
        exec_timeout_s: f64,
        channel_limit: usize,
        keepalive_s: f64,
        keepalive_max: usize,
        auth_pause_ms: u64,
    ) -> Self {
        let (events, rx) = EventBus::new(64);
        let gate = Arc::new(BridgeGate {
            handler: Arc::new(Mutex::new(None)),
        });
        let inner = KernelSshSession::new(
            host,
            port,
            username,
            Vec::new(),
            known_hosts_path.to_string(),
            gate.clone(),
            events.clone(),
            std::time::Duration::from_secs_f64(connect_timeout_s),
            std::time::Duration::from_secs_f64(exec_timeout_s),
            channel_limit,
            Some(std::time::Duration::from_secs_f64(keepalive_s)),
            keepalive_max,
            std::time::Duration::from_millis(auth_pause_ms),
        );
        Self {
            inner: Arc::new(inner),
            gate,
            events,
            rx: Arc::new(Mutex::new(rx)),
            host: host.to_string(),
            port,
        }
    }

    /// Python-колбэк диалога TOFU: (decision, expected, algorithm,
    /// bits, fingerprint) -> (accepted, forget). Без колбэка —
    /// headless-фолбэк (первый контакт — доверять, смена — отказ).
    fn set_hostkey_handler(&self, callback: PyObject) {
        *self.gate.handler.lock().unwrap() = Some(callback);
    }

    /// Подключение с перебором паролей. БЛОКИРУЕТ вызывавший поток до
    /// ответа (в т.ч. диалога TOFU) — вызывать с главного потока
    /// (GUI-диалог). GIL отпускается.
    fn connect(&self, py: Python<'_>, passwords: Vec<String>) -> PyResult<String> {
        let inner = self.inner.clone();
        inner.set_passwords(passwords);
        py.allow_threads(|| {
            runtime()
                .block_on(inner.connect())
                .map_err(ssh_error)
        })
    }

    /// Команда на соединении. Допустима из to_thread (без диалогов).
    #[pyo3(signature = (command, timeout_s = None))]
    fn execute(
        &self,
        py: Python<'_>,
        command: &str,
        timeout_s: Option<f64>,
    ) -> PyResult<PyObject> {
        let inner = self.inner.clone();
        let timeout = timeout_s.map(std::time::Duration::from_secs_f64);
        let result = py.allow_threads(|| {
            runtime()
                .block_on(inner.exec(command, timeout))
                .map_err(ssh_error)
        })?;
        let dict = PyDict::new(py);
        dict.set_item("exit_code", result.exit_code)?;
        dict.set_item("success", result.ok())?;
        dict.set_item("stdout", result.stdout_str())?;
        dict.set_item("stderr", result.stderr_str())?;
        Ok(dict.into_any().unbind())
    }

    /// Стриминг: строки — событиями stream_line из poll(), терминал —
    /// stream_end с exit_code/stderr. Возвращает id команды.
    #[pyo3(signature = (command, timeout_s = None))]
    fn execute_streaming(
        &self,
        py: Python<'_>,
        command: &str,
        timeout_s: Option<f64>,
    ) -> PyResult<u64> {
        let inner = self.inner.clone();
        let timeout = timeout_s.map(std::time::Duration::from_secs_f64);
        let id = py.allow_threads(|| {
            runtime().block_on(async { inner.execute_streaming(command, timeout) })
        });
        Ok(id)
    }

    /// Команда через persist-shell (кусочек 8): один канал, маркерная
    /// рамка, stderr слит в stdout. Для FM на dropbear-кассах.
    #[pyo3(signature = (command, timeout_s = None))]
    fn shell_run(
        &self,
        py: Python<'_>,
        command: &str,
        timeout_s: Option<f64>,
    ) -> PyResult<PyObject> {
        let inner = self.inner.clone();
        let timeout = timeout_s.map(std::time::Duration::from_secs_f64);
        let result = py.allow_threads(|| {
            runtime()
                .block_on(inner.shell_run(command, timeout))
                .map_err(ssh_error)
        })?;
        let dict = PyDict::new(py);
        dict.set_item("exit_code", result.exit_code)?;
        dict.set_item("stdout", String::from_utf8_lossy(&result.stdout).to_string())?;
        dict.set_item("stderr", "")?;
        Ok(dict.into_any().unbind())
    }

    /// SCP-загрузка файла на кассу (протокол SCP-1, кусочек 8).
    #[pyo3(signature = (local, remote, preserve = true))]
    fn scp_upload(
        &self,
        py: Python<'_>,
        local: &str,
        remote: &str,
        preserve: bool,
    ) -> PyResult<()> {
        let inner = self.inner.clone();
        let path = std::path::PathBuf::from(local);
        py.allow_threads(|| {
            runtime()
                .block_on(inner.scp_upload(&path, remote, preserve))
                .map_err(ssh_error)
        })
    }

    /// SCP-скачивание файла с кассы. Возвращает локальный путь.
    #[pyo3(signature = (remote, local, preserve = true))]
    fn scp_download(
        &self,
        py: Python<'_>,
        remote: &str,
        local: &str,
        preserve: bool,
    ) -> PyResult<String> {
        let inner = self.inner.clone();
        let path = std::path::PathBuf::from(local);
        let result = py.allow_threads(|| {
            runtime()
                .block_on(inner.scp_download(remote, &path, preserve))
                .map_err(ssh_error)
        })?;
        Ok(result.to_string_lossy().to_string())
    }

    /// Неблокирующее вычитывание одного события (poll-модель).
    fn poll(&self, py: Python<'_>) -> PyResult<Option<PyObject>> {
        let Ok(mut rx) = self.rx.try_lock() else {
            return Ok(None);
        };
        match rx.try_recv() {
            Ok(event) => Ok(Some(event_to_dict(py, event)?.into_any().unbind())),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
            | Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => Ok(None),
        }
    }

    /// Забыть ключ этого хоста (действие из диалога смены ключа).
    fn forget_host_key(&self) -> PyResult<usize> {
        let inner = self.inner.clone();
        inner
            .known_hosts_forget()
            .map_err(|err| PyRuntimeError::new_err(err.to_string()))
    }

    fn is_connected(&self) -> bool {
        self.inner.is_connected()
    }

    /// Пароль, на котором вошли (для PasswordManager.cache_success).
    #[getter]
    fn last_password(&self) -> Option<String> {
        self.inner.successful_password()
    }

    fn disconnect(&self, py: Python<'_>) -> PyResult<()> {
        let inner = self.inner.clone();
        py.allow_threads(|| {
            runtime().block_on(inner.disconnect());
        });
        Ok(())
    }

    /// Резкий обрыв (GUI, closeEvent) — без ожидания.
    fn abort(&self, py: Python<'_>) -> PyResult<()> {
        let inner = self.inner.clone();
        py.allow_threads(|| inner.abort());
        Ok(())
    }

    /// Открыть интерактивный PTY (терминал). Ошибки: pty_not_connected,
    /// pty_already_open, aborted, transport.
    #[pyo3(signature = (cols = 80, rows = 24, term = "xterm"))]
    fn open_pty(&self, py: Python<'_>, cols: u32, rows: u32, term: &str) -> PyResult<crate::pty::PtyBridge> {
        crate::pty::open_pty(&self.inner, py, cols, rows, term)
    }

    /// Открыть SFTP-сессию. Ошибки: sftp_not_connected, sftp_already_open,
    /// sftp_no_subsystem (dropbear), sftp_timeout.
    fn open_sftp(&self, py: Python<'_>) -> PyResult<crate::sftp::SftpBridge> {
        crate::sftp::open_sftp(&self.inner, py)
    }

    fn __repr__(&self) -> String {
        // Пароли в repr не попадают принципиально (сторож теста).
        format!(
            "SshSession(host={}, port={}, connected={})",
            self.host,
            self.port,
            self.is_connected()
        )
    }
}


