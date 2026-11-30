//! Модель экрана — построчный порт pyte.screens.Screen 0.8.2.
//!
//! Отличия от pyte только в представлении данных: буфер плотный
//! (`Vec<Vec<Cell>>` вместо разреженных dict) — семантика та же,
//! потому что StaticDefaultDict в pyte всегда возвращает одну ячейку
//! по умолчанию, а все операции пишут в явные координаты.

use std::collections::BTreeSet;

use unicode_normalization::UnicodeNormalization;

use crate::charsets;
use crate::graphics as g;
use crate::modes as mo;
use crate::width::char_width;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub data: String,
    pub fg: String,
    pub bg: String,
    pub bold: bool,
    pub italics: bool,
    pub underscore: bool,
    pub strikethrough: bool,
    pub reverse: bool,
    pub blink: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            data: " ".to_string(),
            fg: "default".to_string(),
            bg: "default".to_string(),
            bold: false,
            italics: false,
            underscore: false,
            strikethrough: false,
            reverse: false,
            blink: false,
        }
    }
}

impl Cell {
    fn with_data(&self, data: &str) -> Cell {
        Cell {
            data: data.to_string(),
            ..self.clone()
        }
    }

    fn empty_data(&self) -> Cell {
        Cell {
            data: String::new(),
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Cursor {
    pub x: usize,
    pub y: usize,
    pub attrs: Cell,
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Margins {
    pub top: usize,
    pub bottom: usize,
}

/// События, которые pyte отдавал методам экрана (python перехватывал).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    WriteProcessInput(String),
}

pub struct Screen {
    pub columns: usize,
    pub lines: usize,
    pub buffer: Vec<Vec<Cell>>,
    pub dirty: BTreeSet<usize>,
    pub mode: BTreeSet<u32>,
    pub margins: Option<Margins>,
    pub cursor: Cursor,
    pub title: String,
    pub icon_name: String,
    pub charset: usize,
    pub g0_charset: Vec<char>,
    pub g1_charset: Vec<char>,
    pub tabstops: BTreeSet<usize>,
    savepoints: Vec<Savepoint>,
    saved_columns: Option<usize>,
    /// События DA/DSR (write_process_input) с последнего осушения.
    pub events: Vec<Event>,
    /// Когда true, index() при скролле вверх отдаёт уходящую верхнюю
    /// строку в `scrolled_lines` (scrollback primary-экрана).
    pub scroll_notify: bool,
    pub scrolled_lines: Vec<Vec<Cell>>,
}

struct Savepoint {
    cursor: Cursor,
    g0_charset: Vec<char>,
    g1_charset: Vec<char>,
    charset: usize,
    origin: bool,
    wrap: bool,
}

impl Screen {
    pub fn new(columns: usize, lines: usize) -> Self {
        let mut screen = Screen {
            columns,
            lines,
            buffer: vec![],
            dirty: BTreeSet::new(),
            mode: BTreeSet::new(),
            margins: None,
            cursor: Cursor::default(),
            title: String::new(),
            icon_name: String::new(),
            charset: 0,
            g0_charset: charsets::lat1_map(),
            g1_charset: charsets::vt100_map(),
            tabstops: BTreeSet::new(),
            savepoints: Vec::new(),
            saved_columns: None,
            events: Vec::new(),
            scroll_notify: false,
            scrolled_lines: Vec::new(),
        };
        screen.reset();
        screen
    }

    pub fn default_char(&self) -> Cell {
        Cell {
            reverse: self.mode.contains(&mo::DECSCNM),
            ..Cell::default()
        }
    }

    pub fn reset(&mut self) {
        self.dirty.extend(0..self.lines);
        self.buffer = vec![vec![self.default_char(); self.columns]; self.lines];
        self.margins = None;
        self.mode = mo::DEFAULT_MODE.iter().copied().collect();
        self.title = String::new();
        self.icon_name = String::new();
        self.charset = 0;
        self.g0_charset = charsets::lat1_map();
        self.g1_charset = charsets::vt100_map();
        self.tabstops = (8..self.columns).step_by(8).collect();
        self.cursor = Cursor::default();
        self.cursor_position(None, None);
        self.saved_columns = None;
        self.savepoints.clear();
        self.events.clear();
        self.scrolled_lines.clear();
    }

    pub fn resize(&mut self, lines: Option<usize>, columns: Option<usize>) {
        let lines = lines.unwrap_or(self.lines);
        let columns = columns.unwrap_or(self.columns);
        if lines == self.lines && columns == self.columns {
            return;
        }
        self.dirty.extend(0..lines);
        if lines < self.lines {
            self.save_cursor();
            self.cursor_position(Some(0), Some(0));
            self.delete_lines(Some(self.lines - lines));
            self.restore_cursor();
        }
        if columns > self.columns {
            let extra = columns - self.columns;
            let def = self.default_char();
            for line in &mut self.buffer {
                line.extend(std::iter::repeat_n(def.clone(), extra));
            }
        } else if columns < self.columns {
            for line in &mut self.buffer {
                line.truncate(columns);
            }
        }
        if lines > self.lines {
            let extra_rows = lines - self.lines;
            for _ in 0..extra_rows {
                let def = self.default_char();
                self.buffer.push(vec![def; columns]);
            }
        }
        self.lines = lines;
        self.columns = columns;
        // Плотный буфер держим строго lines×columns (pyte — разреженный,
        // лишние строки у него исчезают сами).
        if self.buffer.len() > self.lines {
            self.buffer.truncate(self.lines);
        }
        while self.buffer.len() < self.lines {
            let def = self.default_char();
            self.buffer.push(vec![def; self.columns]);
        }
        self.set_margins(None, None);
    }

    pub fn set_margins(&mut self, top: Option<usize>, bottom: Option<usize>) {
        if (top.is_none() || top == Some(0)) && bottom.is_none() {
            self.margins = None;
            return;
        }
        let (cur_top, cur_bottom) = self.margins_or_bounds();
        let top = match top {
            None => cur_top,
            Some(t) => (t.saturating_sub(1)).min(self.lines - 1),
        };
        let bottom = match bottom {
            None => cur_bottom,
            Some(b) => (b.saturating_sub(1)).min(self.lines - 1),
        };
        // VT102/VT220 требуют регион >= 2 строк, но aptitude и другие
        // полагаются на меньшие — как pyte, практичность выше чистоты.
        if bottom > top {
            self.margins = Some(Margins { top, bottom });
            self.cursor_position(None, None);
        }
    }

    fn margins_or_bounds(&self) -> (usize, usize) {
        match self.margins {
            Some(m) => (m.top, m.bottom),
            None => (0, self.lines - 1),
        }
    }

    pub fn set_mode(&mut self, modes: &[u32], private: bool) {
        let mode_list: Vec<u32> = if private {
            modes.iter().map(|m| m << 5).collect()
        } else {
            modes.to_vec()
        };
        if mode_list.contains(&mo::DECSCNM) {
            self.dirty.extend(0..self.lines);
        }
        self.mode.extend(mode_list.iter().copied());

        if self.mode.contains(&mo::DECCOLM) && mode_list.contains(&mo::DECCOLM) {
            self.saved_columns = Some(self.columns);
            self.resize(None, Some(132));
            self.erase_in_display(2);
            self.cursor_position(None, None);
        }
        if mode_list.contains(&mo::DECOM) {
            self.cursor_position(None, None);
        }
        if mode_list.contains(&mo::DECSCNM) {
            for line in &mut self.buffer {
                for cell in line.iter_mut() {
                    cell.reverse = true;
                }
            }
            self.select_graphic_rendition(&[7]);
        }
        if mode_list.contains(&mo::DECTCEM) {
            self.cursor.hidden = false;
        }
    }

    pub fn reset_mode(&mut self, modes: &[u32], private: bool) {
        let mode_list: Vec<u32> = if private {
            modes.iter().map(|m| m << 5).collect()
        } else {
            modes.to_vec()
        };
        if mode_list.contains(&mo::DECSCNM) {
            self.dirty.extend(0..self.lines);
        }
        for m in &mode_list {
            self.mode.remove(m);
        }

        if mode_list.contains(&mo::DECCOLM) {
            if self.columns == 132 && self.saved_columns.is_some() {
                let saved = self.saved_columns.take().unwrap();
                self.resize(None, Some(saved));
            }
            self.erase_in_display(2);
            self.cursor_position(None, None);
        }
        if mode_list.contains(&mo::DECOM) {
            self.cursor_position(None, None);
        }
        if mode_list.contains(&mo::DECSCNM) {
            for line in &mut self.buffer {
                for cell in line.iter_mut() {
                    cell.reverse = false;
                }
            }
            self.select_graphic_rendition(&[27]);
        }
        if mode_list.contains(&mo::DECTCEM) {
            self.cursor.hidden = true;
        }
    }

    pub fn define_charset(&mut self, code: &str, mode: &str) {
        if code == "B" {
            if mode == "(" {
                self.g0_charset = charsets::lat1_map();
            } else if mode == ")" {
                self.g1_charset = charsets::lat1_map();
            }
        } else if code == "0" {
            if mode == "(" {
                self.g0_charset = charsets::vt100_map();
            } else if mode == ")" {
                self.g1_charset = charsets::vt100_map();
            }
        }
    }

    pub fn shift_in(&mut self) {
        self.charset = 0;
    }

    pub fn shift_out(&mut self) {
        self.charset = 1;
    }

    pub fn draw(&mut self, data: &str) {
        let translated = if self.charset != 0 {
            charsets::translate(&self.g1_charset, data)
        } else {
            charsets::translate(&self.g0_charset, data)
        };
        for ch in translated.chars() {
            let char_width = char_width(ch);

            if self.cursor.x == self.columns {
                if self.mode.contains(&mo::DECAWM) {
                    self.dirty.insert(self.cursor.y);
                    self.carriage_return();
                    self.linefeed();
                } else if char_width > 0 {
                    self.cursor.x = self.cursor.x.saturating_sub(char_width as usize);
                }
            }

            if self.mode.contains(&mo::IRM) && char_width > 0 {
                self.insert_characters(Some(char_width as usize));
            }

            let y = self.cursor.y;
            let x = self.cursor.x;
            let cols = self.columns;
            let attrs = self.cursor.attrs.clone();
            if char_width == 1 {
                self.buffer[y][x] = attrs.with_data(&ch.to_string());
            } else if char_width == 2 {
                self.buffer[y][x] = attrs.with_data(&ch.to_string());
                if x + 1 < cols {
                    self.buffer[y][x + 1] = attrs.empty_data();
                }
            } else if char_width == 0 && is_combining(ch) {
                if x > 0 {
                    let last = self.buffer[y][x - 1].clone();
                    let normalized: String = (last.data.chars().chain(std::iter::once(ch)))
                        .collect::<String>()
                        .nfc()
                        .collect();
                    self.buffer[y][x - 1] = last.with_data(&normalized);
                } else if y > 0 {
                    let last = self.buffer[y - 1][cols - 1].clone();
                    let normalized: String = (last.data.chars().chain(std::iter::once(ch)))
                        .collect::<String>()
                        .nfc()
                        .collect();
                    self.buffer[y - 1][cols - 1] = last.with_data(&normalized);
                }
            } else {
                break;
            }

            if char_width > 0 {
                self.cursor.x = (self.cursor.x + char_width as usize).min(self.columns);
            }
        }
        self.dirty.insert(self.cursor.y);
    }

    pub fn carriage_return(&mut self) {
        self.cursor.x = 0;
    }

    pub fn index(&mut self) {
        let (top, bottom) = self.margins_or_bounds();
        if self.cursor.y == bottom {
            self.dirty.extend(0..self.lines);
            if self.scroll_notify {
                let line = self.buffer[top].clone();
                self.scrolled_lines.push(line);
            }
            for y in top..bottom {
                self.buffer[y] = self.buffer[y + 1].clone();
            }
            self.buffer[bottom] = vec![self.default_char(); self.columns];
        } else {
            self.cursor_down(None);
        }
    }

    pub fn reverse_index(&mut self) {
        let (top, bottom) = self.margins_or_bounds();
        if self.cursor.y == top {
            self.dirty.extend(0..self.lines);
            for y in (top + 1..=bottom).rev() {
                self.buffer[y] = self.buffer[y - 1].clone();
            }
            self.buffer[top] = vec![self.default_char(); self.columns];
        } else {
            self.cursor_up(None);
        }
    }

    pub fn linefeed(&mut self) {
        self.index();
        if self.mode.contains(&mo::LNM) {
            self.carriage_return();
        }
    }

    pub fn tab(&mut self) {
        let column = self
            .tabstops
            .range(self.cursor.x + 1..)
            .next()
            .copied()
            .unwrap_or(self.columns - 1);
        self.cursor.x = column;
    }

    pub fn backspace(&mut self) {
        self.cursor_back(None);
    }

    pub fn save_cursor(&mut self) {
        self.savepoints.push(Savepoint {
            cursor: self.cursor.clone(),
            g0_charset: self.g0_charset.clone(),
            g1_charset: self.g1_charset.clone(),
            charset: self.charset,
            origin: self.mode.contains(&mo::DECOM),
            wrap: self.mode.contains(&mo::DECAWM),
        });
    }

    pub fn restore_cursor(&mut self) {
        if let Some(sp) = self.savepoints.pop() {
            self.g0_charset = sp.g0_charset;
            self.g1_charset = sp.g1_charset;
            self.charset = sp.charset;
            if sp.origin {
                // pyte вызывает set_mode: DECOM требует курсор в home.
                self.set_mode(&[mo::DECOM], false);
            }
            if sp.wrap {
                self.set_mode(&[mo::DECAWM], false);
            }
            self.cursor = sp.cursor;
            self.ensure_hbounds();
            self.ensure_vbounds(true);
        } else {
            self.mode.remove(&mo::DECOM);
            self.cursor_position(None, None);
        }
    }

    pub fn insert_lines(&mut self, count: Option<usize>) {
        let count = count.unwrap_or(1);
        let (top, bottom) = self.margins_or_bounds();
        if top <= self.cursor.y && self.cursor.y <= bottom {
            self.dirty.extend(self.cursor.y..self.lines);
            let cy = self.cursor.y;
            for y in (cy..=bottom).rev() {
                if y + count <= bottom {
                    let moved = self.buffer[y].clone();
                    self.buffer[y + count] = moved;
                }
                self.buffer[y] = vec![self.default_char(); self.columns];
            }
            self.carriage_return();
        }
    }

    pub fn delete_lines(&mut self, count: Option<usize>) {
        let count = count.unwrap_or(1);
        let (top, bottom) = self.margins_or_bounds();
        if top <= self.cursor.y && self.cursor.y <= bottom {
            self.dirty.extend(self.cursor.y..self.lines);
            let cy = self.cursor.y;
            for y in cy..=bottom {
                if y + count <= bottom {
                    self.buffer[y] = self.buffer[y + count].clone();
                } else {
                    self.buffer[y] = vec![self.default_char(); self.columns];
                }
            }
            self.carriage_return();
        }
    }

    pub fn insert_characters(&mut self, count: Option<usize>) {
        self.dirty.insert(self.cursor.y);
        let count = count.unwrap_or(1);
        let cy = self.cursor.y;
        let cx = self.cursor.x;
        let cols = self.columns;
        let def = self.default_char();
        let line = &mut self.buffer[cy];
        // Сдвиг вправо: pyte итерирует x от columns вниз до cursor.x,
        // копируя line[x] -> line[x+count] (x+count <= columns).
        let mut dest = cols;
        while dest > cx + count && dest > 0 {
            dest -= 1;
            line[dest] = line[dest - count].clone();
        }
        let end = (cx + count).min(cols);
        for cell in line.iter_mut().skip(cx).take(end.saturating_sub(cx)) {
            *cell = def.clone();
        }
    }

    pub fn delete_characters(&mut self, count: Option<usize>) {
        self.dirty.insert(self.cursor.y);
        let count = count.unwrap_or(1);
        let cy = self.cursor.y;
        let cx = self.cursor.x;
        let cols = self.columns;
        let mut line = self.buffer[cy].clone();
        for x in cx..cols {
            if x + count <= cols {
                line[x] = line
                    .get(x + count)
                    .cloned()
                    .unwrap_or_else(|| self.default_char());
            } else {
                line[x] = self.default_char();
            }
        }
        self.buffer[cy] = line;
    }

    pub fn erase_characters(&mut self, count: Option<usize>) {
        self.dirty.insert(self.cursor.y);
        let count = count.unwrap_or(1);
        let cy = self.cursor.y;
        let cx = self.cursor.x;
        let attrs = self.cursor.attrs.clone();
        for x in cx..(cx + count).min(self.columns) {
            self.buffer[cy][x] = attrs.clone();
        }
    }

    pub fn erase_in_line(&mut self, how: u32) {
        self.dirty.insert(self.cursor.y);
        let cy = self.cursor.y;
        let cx = self.cursor.x;
        let cols = self.columns;
        let range: Vec<usize> = match how {
            0 => (cx..cols).collect(),
            1 => (0..(cx + 1).min(cols)).collect(),
            2 => (0..cols).collect(),
            _ => vec![],
        };
        let attrs = self.cursor.attrs.clone();
        for x in range {
            self.buffer[cy][x] = attrs.clone();
        }
    }

    pub fn erase_in_display(&mut self, how: u32) {
        let range: Vec<usize> = match how {
            0 => (self.cursor.y + 1..self.lines).collect(),
            1 => (0..self.cursor.y).collect(),
            2 | 3 => (0..self.lines).collect(),
            _ => vec![],
        };
        self.dirty.extend(range.iter().copied());
        let attrs = self.cursor.attrs.clone();
        for &y in &range {
            for x in 0..self.columns {
                self.buffer[y][x] = attrs.clone();
            }
        }
        if how == 0 || how == 1 {
            self.erase_in_line(how);
        }
    }

    pub fn set_tab_stop(&mut self) {
        self.tabstops.insert(self.cursor.x);
    }

    pub fn clear_tab_stop(&mut self, how: u32) {
        if how == 0 {
            self.tabstops.remove(&self.cursor.x);
        } else if how == 3 {
            self.tabstops.clear();
        }
    }

    pub fn ensure_hbounds(&mut self) {
        self.cursor.x = self.cursor.x.min(self.columns - 1);
    }

    pub fn ensure_vbounds(&mut self, use_margins: bool) {
        let (top, bottom) =
            if (use_margins || self.mode.contains(&mo::DECOM)) && self.margins.is_some() {
                self.margins_or_bounds()
            } else {
                (0, self.lines - 1)
            };
        self.cursor.y = self.cursor.y.clamp(top, bottom);
    }

    pub fn cursor_up(&mut self, count: Option<usize>) {
        let (top, _) = self.margins_or_bounds();
        self.cursor.y = self.cursor.y.saturating_sub(count.unwrap_or(1)).max(top);
    }

    pub fn cursor_up1(&mut self, count: Option<usize>) {
        self.cursor_up(count);
        self.carriage_return();
    }

    pub fn cursor_down(&mut self, count: Option<usize>) {
        let (_, bottom) = self.margins_or_bounds();
        self.cursor.y = (self.cursor.y + count.unwrap_or(1)).min(bottom);
    }

    pub fn cursor_down1(&mut self, count: Option<usize>) {
        self.cursor_down(count);
        self.carriage_return();
    }

    pub fn cursor_back(&mut self, count: Option<usize>) {
        if self.cursor.x == self.columns {
            self.cursor.x -= 1;
        }
        self.cursor.x = self.cursor.x.saturating_sub(count.unwrap_or(1));
        self.ensure_hbounds();
    }

    pub fn cursor_forward(&mut self, count: Option<usize>) {
        self.cursor.x += count.unwrap_or(1);
        self.ensure_hbounds();
    }

    pub fn cursor_position(&mut self, line: Option<usize>, column: Option<usize>) {
        let column = column.unwrap_or(1).saturating_sub(1);
        let mut line = line.unwrap_or(1).saturating_sub(1);
        if self.mode.contains(&mo::DECOM) {
            if let Some(m) = self.margins {
                line += m.top;
                if !(m.top <= line && line <= m.bottom) {
                    return;
                }
            }
        }
        self.cursor.x = column;
        self.cursor.y = line;
        self.ensure_hbounds();
        self.ensure_vbounds(false);
    }

    pub fn cursor_to_column(&mut self, column: Option<usize>) {
        self.cursor.x = column.unwrap_or(1).saturating_sub(1);
        self.ensure_hbounds();
    }

    pub fn cursor_to_line(&mut self, line: Option<usize>) {
        self.cursor.y = line.unwrap_or(1).saturating_sub(1);
        if self.mode.contains(&mo::DECOM) {
            if let Some(m) = self.margins {
                self.cursor.y += m.top;
            }
        }
        self.ensure_vbounds(false);
    }

    pub fn alignment_display(&mut self) {
        self.dirty.extend(0..self.lines);
        for line in &mut self.buffer {
            for cell in line.iter_mut() {
                cell.data = "E".to_string();
            }
        }
    }

    pub fn select_graphic_rendition(&mut self, attrs: &[u32]) {
        if attrs.is_empty() || attrs == [0] {
            self.cursor.attrs = self.default_char();
            return;
        }
        let mut replace_fg: Option<String> = None;
        let mut replace_bg: Option<String> = None;
        let mut replace: Vec<(&'static str, bool)> = Vec::new();
        let mut stack: Vec<u32> = attrs.iter().rev().copied().collect();
        let palette = g::fg_bg_256();

        while let Some(attr) = stack.pop() {
            if attr == 0 {
                // Полный сброс: как pyte — replace.update(default_char._asdict()).
                let d = self.default_char();
                replace_fg = Some(d.fg.clone());
                replace_bg = Some(d.bg.clone());
                replace.clear();
                replace.extend([
                    ("bold", d.bold),
                    ("italics", d.italics),
                    ("underscore", d.underscore),
                    ("strikethrough", d.strikethrough),
                    ("reverse", d.reverse),
                    ("blink", d.blink),
                ]);
            } else if let Some(color) = g::lookup(g::FG_ANSI, attr) {
                replace_fg = Some(color.to_string());
            } else if let Some(color) = g::lookup(g::BG_ANSI, attr) {
                replace_bg = Some(color.to_string());
            } else if let Some((_, name, value)) = g::TEXT.iter().find(|&&(k, _, _)| k == attr) {
                replace.push((name, *value));
            } else if let Some(color) = g::lookup(g::FG_AIXTERM, attr) {
                replace_fg = Some(color.to_string());
            } else if let Some(color) = g::lookup(g::BG_AIXTERM, attr) {
                replace_bg = Some(color.to_string());
            } else if attr == g::FG_256 || attr == g::BG_256 {
                let key_fg = attr == g::FG_256;
                if let Some(n) = stack.pop() {
                    if n == 5 {
                        if let Some(m) = stack.pop() {
                            let color = palette
                                .get(m as usize)
                                .cloned()
                                .unwrap_or_else(|| "000000".to_string());
                            if key_fg {
                                replace_fg = Some(color);
                            } else {
                                replace_bg = Some(color);
                            }
                        }
                    } else if n == 2 {
                        let (r, gr, b) = (stack.pop(), stack.pop(), stack.pop());
                        if let (Some(b), Some(gr), Some(r)) = (b, gr, r) {
                            let color = format!("{r:02x}{gr:02x}{b:02x}");
                            if key_fg {
                                replace_fg = Some(color);
                            } else {
                                replace_bg = Some(color);
                            }
                        }
                    }
                }
            }
        }

        if let Some(fg) = replace_fg {
            self.cursor.attrs.fg = fg;
        }
        if let Some(bg) = replace_bg {
            self.cursor.attrs.bg = bg;
        }
        for (name, value) in replace {
            match name {
                "bold" => self.cursor.attrs.bold = value,
                "italics" => self.cursor.attrs.italics = value,
                "underscore" => self.cursor.attrs.underscore = value,
                "strikethrough" => self.cursor.attrs.strikethrough = value,
                "reverse" => self.cursor.attrs.reverse = value,
                "blink" => self.cursor.attrs.blink = value,
                _ => {}
            }
        }
    }

    pub fn report_device_attributes(&mut self, mode: u32, private: bool) {
        if mode == 0 && !private {
            self.events
                .push(Event::WriteProcessInput("\x1b[?6c".to_string()));
        }
    }

    pub fn report_device_status(&mut self, mode: u32) {
        if mode == 5 {
            self.events
                .push(Event::WriteProcessInput("\x1b[0n".to_string()));
        } else if mode == 6 {
            let x = self.cursor.x + 1;
            let mut y = self.cursor.y + 1;
            if self.mode.contains(&mo::DECOM) {
                if let Some(m) = self.margins {
                    y -= m.top;
                }
            }
            self.events
                .push(Event::WriteProcessInput(format!("\x1b[{y};{x}R")));
        }
    }
}

fn is_combining(ch: char) -> bool {
    // Приближение unicodedata.combining(ch) != 0: combining-диакритика
    // имеет нулевую ширину. Экзотические нулевые сепараторы (ZWJ и т.п.)
    // pyte тоже объединяет не всегда — расхождение возможно только на
    // экзотике, в терминале не встречается.
    char_width(ch) == 0
}

#[cfg(test)]
mod tests {
    use super::Screen;

    #[test]
    fn erase_to_start_at_pending_wrap_cursor() {
        let mut screen = Screen::new(4, 2);
        screen.cursor.x = 4;
        screen.erase_in_line(1);
        assert_eq!(screen.buffer[0].len(), 4);
    }
}
