//! Мост VT100-эмулятора (кусочек 11): pyclass Vt100 — тонкая обёртка
//! над cc_vt100::Emulator. Ячейки отдаются кортежами в порядке полей
//! pyte.Char: data, fg, bg, bold, italics, underscore, strikethrough,
//! reverse, blink.

use pyo3::prelude::*;
use pyo3::types::{PyAny, PyBool, PyDict, PyList, PyString, PyTuple};

use cc_vt100::{EmuEvent, Emulator};

#[pyclass]
pub struct Vt100 {
    inner: Emulator,
}

#[pymethods]
impl Vt100 {
    #[new]
    #[pyo3(signature = (cols=80, rows=24, scrollback_lines=5000))]
    fn new(cols: usize, rows: usize, scrollback_lines: usize) -> Self {
        Vt100 { inner: Emulator::new(cols, rows, scrollback_lines) }
    }

    /// Скормить чанк вывода удалённой стороны.
    fn feed(&mut self, text: &str) {
        self.inner.feed(text);
    }

    fn resize(&mut self, rows: usize, cols: usize) {
        self.inner.resize(rows, cols);
    }

    #[getter]
    fn cols(&self) -> usize {
        self.inner.cols
    }

    #[getter]
    fn rows(&self) -> usize {
        self.inner.rows
    }

    /// (x, y) курсора активного экрана.
    fn cursor(&self) -> (usize, usize) {
        self.inner.cursor()
    }

    fn cursor_hidden(&self) -> bool {
        self.inner.cursor_hidden()
    }

    fn in_alternate(&self) -> bool {
        self.inner.in_alternate()
    }

    /// Строка `index` (scrollback + экран) или None за пределами.
    fn line_at<'py>(
        &mut self,
        py: Python<'py>,
        index: usize,
    ) -> Option<Bound<'py, PyList>> {
        let cells = self.inner.line_at(index)?;
        let row: Vec<Bound<'py, PyAny>> = cells
            .iter()
            .map(|c| {
                let items: Vec<Bound<'py, PyAny>> = vec![
                    PyString::new(py, &c.data).into_any(),
                    PyString::new(py, &c.fg).into_any(),
                    PyString::new(py, &c.bg).into_any(),
                    PyBool::new(py, c.bold).to_owned().into_any(),
                    PyBool::new(py, c.italics).to_owned().into_any(),
                    PyBool::new(py, c.underscore).to_owned().into_any(),
                    PyBool::new(py, c.strikethrough).to_owned().into_any(),
                    PyBool::new(py, c.reverse).to_owned().into_any(),
                    PyBool::new(py, c.blink).to_owned().into_any(),
                ];
                PyTuple::new(py, items)
                    .map(|t| t.into_any())
                    .unwrap_or_else(|_| PyDict::new(py).into_any())
            })
            .collect();
        PyList::new(py, row).ok()
    }

    fn total_lines(&self) -> usize {
        self.inner.total_lines()
    }

    /// Прокрутка viewport: положительное — к живому экрану.
    fn scroll_view(&mut self, delta: i64) {
        self.inner.scroll_view(delta);
    }

    fn scroll_to(&mut self, offset: usize) {
        self.inner.scroll_to(offset);
    }

    #[getter]
    fn scroll_offset(&self) -> usize {
        self.inner.scroll_offset
    }

    #[setter]
    fn set_scroll_offset(&mut self, value: usize) {
        self.inner.scroll_to(value);
    }

    fn clear_scrollback(&mut self) {
        self.inner.clear_scrollback();
    }

    fn reset(&mut self) {
        self.inner.reset();
    }

    /// Осушить накопленные события: список (kind, payload), где kind —
    /// "title" | "bell" | "write" | "keypad" | "mode".
    fn drain_events(&mut self) -> Vec<(String, String)> {
        self.inner
            .drain_events()
            .into_iter()
            .map(|ev| match ev {
                EmuEvent::Title(s) => ("title".to_string(), s),
                EmuEvent::Bell => ("bell".to_string(), String::new()),
                EmuEvent::WriteProcessInput(s) => ("write".to_string(), s),
                EmuEvent::Keypad(on) => {
                    ("keypad".to_string(), if on { "1" } else { "0" }.to_string())
                }
                EmuEvent::PrivateMode(mode, on) => {
                    let flag = if on { 1 } else { 0 };
                    ("mode".to_string(), format!("{mode}:{flag}"))
                }
            })
            .collect()
    }
}
