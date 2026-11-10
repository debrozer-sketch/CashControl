//! Мост VNC: SessionHandle ядра -> pyo3-класс VncSession.
//!
//! Модель — polling-очередь: GUI опрашивает poll() из своего цикла,
//! никаких колбэков через GIL. Runtime tokio — глобальный ленивый
//! multi-thread; block_on допустим из любого потока Python.

use std::sync::OnceLock;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict};

use cc_core::vnc::{Cmd, Depth, SessionHandle, VncEvent};

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

fn parse_depth(value: &str) -> PyResult<Depth> {
    match value {
        "bpp8" => Ok(Depth::Bpp8),
        "bpp16" => Ok(Depth::Bpp16),
        "bpp32" => Ok(Depth::Bpp32),
        other => Err(PyValueError::new_err(format!(
            "неизвестная глубина VNC: {other} (ожидается bpp8|bpp16|bpp32)"
        ))),
    }
}

fn event_to_dict(py: Python<'_>, event: VncEvent) -> PyResult<Bound<'_, PyDict>> {
    let dict = PyDict::new(py);
    match event {
        VncEvent::Connected { width, height } => {
            dict.set_item("type", "connected")?;
            dict.set_item("width", width)?;
            dict.set_item("height", height)?;
        }
        VncEvent::Frame { patches } => {
            let list = pyo3::types::PyList::empty(py);
            for patch in patches {
                let item = PyDict::new(py);
                item.set_item("x", patch.x)?;
                item.set_item("y", patch.y)?;
                item.set_item("width", patch.width)?;
                item.set_item("height", patch.height)?;
                item.set_item("rgba", PyBytes::new(py, &patch.rgba))?;
                list.append(item)?;
            }
            dict.set_item("type", "frame")?;
            dict.set_item("patches", list)?;
        }
        VncEvent::Resized { width, height } => {
            dict.set_item("type", "resized")?;
            dict.set_item("width", width)?;
            dict.set_item("height", height)?;
        }
        VncEvent::Bell => {
            dict.set_item("type", "bell")?;
        }
        VncEvent::Closed => {
            dict.set_item("type", "closed")?;
        }
    }
    Ok(dict)
}

#[pyclass]
pub struct VncSession {
    inner: Option<SessionHandle>,
}

#[pymethods]
impl VncSession {
    #[new]
    fn new() -> Self {
        VncSession { inner: None }
    }

    /// Подключиться и запустить актёра (блокирует до рукопожатия,
    /// максимум 5 с). GIL отпускается на время блокировки.
    fn start(&mut self, py: Python<'_>, host: &str, port: u16, depth: &str) -> PyResult<()> {
        if self.inner.is_some() {
            return Err(PyValueError::new_err("сессия уже запущена"));
        }
        let depth = parse_depth(depth)?;
        let handle = py.allow_threads(|| {
            runtime()
                .block_on(cc_core::vnc::spawn(host, port, depth))
                .map_err(|err| PyValueError::new_err(err.to_string()))
        })?;
        self.inner = Some(handle);
        Ok(())
    }

    /// Неблокирующее вычитывание одного события или None.
    fn poll(&mut self, py: Python<'_>) -> PyResult<Option<PyObject>> {
        let inner = match self.inner.as_mut() {
            Some(inner) => inner,
            None => return Ok(None),
        };
        match inner.try_next_event() {
            None => Ok(None),
            Some(Ok(event)) => Ok(Some(event_to_dict(py, event)?.into_any().unbind())),
            Some(Err(err)) => {
                let dict = PyDict::new(py);
                dict.set_item("type", "error")?;
                dict.set_item("message", err.to_string())?;
                Ok(Some(dict.into_any().unbind()))
            }
        }
    }

    fn send_pointer(&mut self, py: Python<'_>, x: u16, y: u16, mask: u8) -> PyResult<()> {
        let inner = self.inner.as_mut().ok_or_else(|| {
            PyValueError::new_err("сессия не запущена")
        })?;
        py.allow_threads(|| {
            runtime()
                .block_on(inner.command(Cmd::Pointer { x, y, mask }))
                .map_err(|err| PyValueError::new_err(err.to_string()))
        })
    }

    fn send_key(&mut self, py: Python<'_>, keysym: u32, down: bool) -> PyResult<()> {
        let inner = self.inner.as_mut().ok_or_else(|| {
            PyValueError::new_err("сессия не запущена")
        })?;
        py.allow_threads(|| {
            runtime()
                .block_on(inner.command(Cmd::Key { keysym, down }))
                .map_err(|err| PyValueError::new_err(err.to_string()))
        })
    }

    fn set_depth(&mut self, py: Python<'_>, depth: &str) -> PyResult<()> {
        let depth = parse_depth(depth)?;
        let inner = self.inner.as_mut().ok_or_else(|| {
            PyValueError::new_err("сессия не запущена")
        })?;
        py.allow_threads(|| {
            runtime()
                .block_on(inner.command(Cmd::SetDepth(depth)))
                .map_err(|err| PyValueError::new_err(err.to_string()))
        })
    }

    /// Остановить сессию и освободить ресурсы. Повторный вызов безвреден.
    fn close(&mut self, py: Python<'_>) -> PyResult<()> {
        if let Some(mut inner) = self.inner.take() {
            py.allow_threads(|| {
                let _ = runtime().block_on(inner.command(Cmd::Close));
            });
        }
        Ok(())
    }
}
