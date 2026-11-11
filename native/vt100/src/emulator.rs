//! Эмулятор терминала — надстройка над Stream+Screen, повторяющая
//! поведение TerminalEmulator из builtin/terminal (кусок 11).
//!
//! В ядре живут: парсер, экраны (primary/alternate), scrollback,
//! alt-screen-переключение, DA/DSR-ответы. Мышь/paste/keypad-клавиши
//! остаются в питоне (тонкая логика без pyte).

use std::collections::VecDeque;

use crate::screen::{Cell, Event as ScreenEvent, Screen};
use crate::stream::{Event, Stream};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmuEvent {
    Title(String),
    Bell,
    WriteProcessInput(String),
    Keypad(bool),
    PrivateMode(u32, bool),
}

pub struct Emulator {
    pub cols: usize,
    pub rows: usize,
    primary: Screen,
    alternate: Screen,
    in_alternate: bool,
    scrollback: VecDeque<Vec<Cell>>,
    scrollback_max: usize,
    pub scroll_offset: usize,
    stream: Stream,
    saved_cursor: Option<(usize, usize)>,
    pending: Vec<EmuEvent>,
}

impl Emulator {
    pub fn new(cols: usize, rows: usize, scrollback_lines: usize) -> Self {
        let mut primary = Screen::new(cols, rows);
        primary.scroll_notify = true;
        Emulator {
            cols,
            rows,
            primary,
            alternate: Screen::new(cols, rows),
            in_alternate: false,
            scrollback: VecDeque::with_capacity(scrollback_lines.min(1024)),
            scrollback_max: scrollback_lines,
            scroll_offset: 0,
            stream: Stream::new(),
            saved_cursor: None,
            pending: Vec::new(),
        }
    }

    fn active(&self) -> &Screen {
        if self.in_alternate {
            &self.alternate
        } else {
            &self.primary
        }
    }

    fn active_mut(&mut self) -> &mut Screen {
        if self.in_alternate {
            &mut self.alternate
        } else {
            &mut self.primary
        }
    }

    pub fn feed(&mut self, text: &str) {
        let stream_events = if self.in_alternate {
            self.stream.feed(text, &mut self.alternate)
        } else {
            self.stream.feed(text, &mut self.primary)
        };
        for ev in stream_events {
            match ev {
                Event::Title(s) => self.pending.push(EmuEvent::Title(s)),
                Event::Bell => self.pending.push(EmuEvent::Bell),
                Event::WriteProcessInput(s) => {
                    self.pending.push(EmuEvent::WriteProcessInput(s))
                }
                Event::Keypad(b) => self.pending.push(EmuEvent::Keypad(b)),
                Event::PrivateMode(m, on) => {
                    self.handle_private_mode(m, on);
                    self.pending.push(EmuEvent::PrivateMode(m, on));
                }
            }
        }
        // DA/DSR-ответы экранов (python патчил write_process_input).
        let screen_events: Vec<ScreenEvent> = if self.in_alternate {
            self.alternate.events.drain(..).collect()
        } else {
            self.primary.events.drain(..).collect()
        };
        for ev in screen_events {
            if let ScreenEvent::WriteProcessInput(s) = ev {
                self.pending.push(EmuEvent::WriteProcessInput(s));
            }
        }
        // Уход строк primary за экран -> scrollback.
        let scrolled: Vec<Vec<Cell>> = self.primary.scrolled_lines.drain(..).collect();
        for line in scrolled {
            if self.scrollback_max == 0 {
                continue;
            }
            if self.scrollback.len() == self.scrollback_max {
                self.scrollback.pop_front();
            }
            self.scrollback.push_back(line);
        }
    }

    fn handle_private_mode(&mut self, mode: u32, enable: bool) {
        if mode == 1049 || mode == 1047 || mode == 47 {
            if enable {
                if !self.in_alternate {
                    let c = &self.primary.cursor;
                    self.saved_cursor = Some((c.x, c.y));
                    self.in_alternate = true;
                    self.scroll_offset = 0;
                    self.alternate.reset();
                }
            } else if self.in_alternate {
                self.in_alternate = false;
                self.scroll_offset = 0;
                if mode == 1049 {
                    if let Some((x, y)) = self.saved_cursor.take() {
                        self.primary.cursor.x = x;
                        self.primary.cursor.y = y;
                    }
                }
            }
        }
        // Режимы 1 (DECCKM), 2004, мышь — python-состояние из событий.
    }

    pub fn resize(&mut self, rows: usize, cols: usize) {
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        self.primary.resize(Some(rows), Some(cols));
        self.alternate.resize(Some(rows), Some(cols));
    }

    pub fn cursor(&self) -> (usize, usize) {
        let c = &self.active().cursor;
        (c.x, c.y)
    }

    pub fn cursor_hidden(&self) -> bool {
        self.active().cursor.hidden
    }

    pub fn in_alternate(&self) -> bool {
        self.in_alternate
    }

    /// Строка для рендера: в alt — экран; иначе scrollback, затем primary.
    pub fn line_at(&mut self, index: usize) -> Option<Vec<Cell>> {
        if self.in_alternate {
            if index < self.rows {
                return Some(self.alternate.buffer[index].clone());
            }
            return None;
        }
        if index < self.scrollback.len() {
            // Строки scrollback могли остаться от другой ширины:
            // нормализуем к текущей ширине (защита рендера).
            let cols = self.cols;
            let mut line = self.scrollback[index].clone();
            if line.len() < cols {
                let def = self.primary.default_char();
                line.resize(cols, def);
                self.scrollback[index] = line.clone();
            } else if line.len() > cols {
                line.truncate(cols);
                self.scrollback[index] = line.clone();
            }
            return Some(line);
        }
        let y = index - self.scrollback.len();
        if y < self.rows {
            return Some(self.primary.buffer[y].clone());
        }
        None
    }

    pub fn total_lines(&self) -> usize {
        self.scrollback.len() + self.rows
    }

    /// Прокрутка viewport: положительное — к живому экрану.
    pub fn scroll_view(&mut self, delta: i64) {
        if self.in_alternate {
            return;
        }
        let next = self.scroll_offset as i64 - delta;
        self.scroll_offset = next.clamp(0, self.scrollback.len() as i64) as usize;
    }

    pub fn scroll_to(&mut self, offset: usize) {
        self.scroll_offset = offset.min(self.scrollback.len());
    }

    pub fn clear_scrollback(&mut self) {
        self.scrollback.clear();
        self.scroll_offset = 0;
    }

    /// Полный сброс (python TerminalEmulator.reset).
    pub fn reset(&mut self) {
        self.primary.reset();
        self.alternate.reset();
        self.in_alternate = false;
        self.scrollback.clear();
        self.scroll_offset = 0;
        self.saved_cursor = None;
        self.pending.clear();
        // Stream-автомат не трогаем — python тоже сохраняет его состояние.
    }

    pub fn drain_events(&mut self) -> Vec<EmuEvent> {
        std::mem::take(&mut self.pending)
    }
}
