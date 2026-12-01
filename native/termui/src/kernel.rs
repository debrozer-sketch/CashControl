//! Обёртка над alacritty_terminal: приём потока PTY и подготовка
//! данных для рендера (клетки с разрешёнными RGB, курсор).

use std::sync::mpsc::{self, Receiver};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Config, RenderableContent, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Color, CursorShape as TermCursorShape, NamedColor, Processor, Rgb,
};

/// Размер экрана: столбцы × строки видимой области.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub columns: usize,
    pub screen_lines: usize,
}

impl Dimensions for Size {
    fn columns(&self) -> usize {
        self.columns
    }
    fn screen_lines(&self) -> usize {
        self.screen_lines
    }
    fn total_lines(&self) -> usize {
        self.screen_lines
    }
}

/// События ядра для транспорта и UI (ответы на запросы терминала).
#[derive(Debug, Clone, PartialEq)]
pub enum KernelEvent {
    /// Ответ, который надо отправить в PTY (DSR/DA/цветовые запросы).
    PtyWrite(String),
    /// Содержимое экрана изменилось.
    Wakeup,
    /// OSC-заголовок окна.
    Title(String),
    /// Запрошено копирование в буфер (OSC 52).
    ClipboardStore(String),
    Bell,
}

#[derive(Clone)]
struct EventProxy(mpsc::Sender<Event>);

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

/// Одна клетка экрана в готовом к растеризации виде.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub c: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub underline: bool,
    pub strikeout: bool,
}

/// Форма курсора.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Underline,
    Beam,
    Hidden,
}

/// Модель экрана для рендера: линейный массив клеток и курсор.
pub struct RenderModel {
    pub size: Size,
    pub cells: Vec<Cell>,
    pub cursor: (usize, usize),
    pub cursor_shape: CursorShape,
}

impl RenderModel {
    /// Клетка по координатам (столбец, строка).
    pub fn cell(&self, col: usize, row: usize) -> Option<&Cell> {
        self.cells.get(row * self.size.columns + col)
    }
}

/// Состояние режимов терминала (для кодирования клавиш и вставки).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TermState {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
}

/// Обёртка над Term: владеет эмулятором и парсером escape-последовательностей.
pub struct TermKernel {
    term: Term<EventProxy>,
    processor: Processor,
    events: Receiver<Event>,
    size: Size,
    /// Накопленное смещение конца клавиатурного выделения от курсора
    /// и сторона якоря.
    sel_delta: Option<(Side, (i32, i32))>,
    /// Активное совпадение поиска: (абсолютная линия, колонка, длина).
    search_match: Option<(i32, usize, usize)>,
}

impl TermKernel {
    pub fn new(size: Size) -> Self {
        let (tx, rx) = mpsc::channel();
        let term = Term::new(Config::default(), &size, EventProxy(tx));
        Self {
            term,
            processor: Processor::new(),
            events: rx,
            size,
            sel_delta: None,
            search_match: None,
        }
    }

    /// Размер экрана.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Поток байт из PTY → эмулятор.
    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.processor.advance(&mut self.term, bytes);
    }

    /// Изменение размера; параллельно надо отправить window_change
    /// серверу (PtySession::resize).
    pub fn resize(&mut self, size: Size) {
        self.size = size;
        self.term.resize(size);
    }

    /// Забрать накопленные события ядра.
    pub fn take_events(&mut self) -> Vec<KernelEvent> {
        let mut out = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Wakeup => out.push(KernelEvent::Wakeup),
                Event::PtyWrite(text) => out.push(KernelEvent::PtyWrite(text)),
                Event::Title(title) => out.push(KernelEvent::Title(title)),
                Event::ResetTitle => out.push(KernelEvent::Title(String::new())),
                Event::Bell => out.push(KernelEvent::Bell),
                Event::ClipboardStore(_, text) => out.push(KernelEvent::ClipboardStore(text)),
                Event::ClipboardLoad(_, format) => {
                    // Буфер не отдаём: отвечаем пустой строкой.
                    out.push(KernelEvent::PtyWrite(format("")));
                }
                Event::ColorRequest(index, format) => {
                    let rgb = self.term.colors()[index].unwrap_or_else(|| indexed_rgb(index));
                    out.push(KernelEvent::PtyWrite(format(rgb)));
                }
                Event::TextAreaSizeRequest(format) => {
                    let size = alacritty_terminal::event::WindowSize {
                        num_lines: self.size.screen_lines as u16,
                        num_cols: self.size.columns as u16,
                        // Клетка подставляется рендером; точность не критична.
                        cell_width: 9,
                        cell_height: 18,
                    };
                    out.push(KernelEvent::PtyWrite(format(size)));
                }
                Event::MouseCursorDirty
                | Event::CursorBlinkingChange
                | Event::Exit
                | Event::ChildExit(_) => {}
            }
        }
        out
    }

    /// Режимы, нужные кодированию клавиш.
    pub fn term_state(&self) -> TermState {
        let mode = self.term.mode();
        TermState {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            app_keypad: mode.contains(TermMode::APP_KEYPAD),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        }
    }

    // --- Выделение (координаты мыши — строки вьюпорта, 0 = верх).

    /// Точка грида из координат вьюпорта (с учётом прокрутки).
    fn point_at(&self, col: usize, row: usize) -> Point<Line, Column> {
        let offset = self.term.grid().display_offset();
        let line = row as i32 - offset as i32;
        let top = self.term.topmost_line().0;
        let bottom = self.term.screen_lines() as i32 - 1;
        Point::new(
            Line(line.clamp(top, bottom)),
            Column(col.min(self.size.columns.saturating_sub(1))),
        )
    }

    /// Начать новое линейное выделение (мышью).
    pub fn start_selection(&mut self, col: usize, row: usize) {
        let point = self.point_at(col, row);
        self.term.selection = Some(Selection::new(SelectionType::Simple, point, Side::Left));
        self.sel_delta = None;
    }

    /// Двойной клик: выделить слово / путь / IP (Semantic).
    pub fn start_semantic_selection(&mut self, col: usize, row: usize) {
        let point = self.point_at(col, row);
        self.term.selection = Some(Selection::new(SelectionType::Semantic, point, Side::Left));
        self.sel_delta = None;
    }

    /// Тройной клик: выделить всю строку целиком (Lines).
    pub fn start_line_selection(&mut self, col: usize, row: usize) {
        let point = self.point_at(col, row);
        self.term.selection = Some(Selection::new(SelectionType::Lines, point, Side::Left));
        self.sel_delta = None;
    }

    /// Расширить выделение (drag / shift+клик); без выделения — начать.
    pub fn update_selection(&mut self, col: usize, row: usize) {
        let point = self.point_at(col, row);
        if let Some(sel) = &mut self.term.selection {
            sel.update(point, Side::Right);
        } else {
            self.term.selection = Some(Selection::new(SelectionType::Simple, point, Side::Left));
        }
        self.sel_delta = None;
    }

    /// Shift+стрелки: расширить выделение от курсора с накоплением
    /// смещения. Возвращает true, если состояние изменилось.
    pub fn keyboard_extend_selection(&mut self, dcol: i32, drow: i32) -> bool {
        let cursor = self.term.grid().cursor.point;
        let (anchor_side, (dc, dr)) = match self.sel_delta {
            None => {
                // Якорь: правая граница клетки при движении влево —
                // иначе клетка под курсором выпадает из выделения.
                let side = if dcol < 0 { Side::Right } else { Side::Left };
                (side, (dcol, drow))
            }
            Some((side, (c, r))) => (side, (c + dcol, r + drow)),
        };
        self.sel_delta = Some((anchor_side, (dc, dr)));
        let top = self.term.topmost_line().0;
        let bottom = self.term.screen_lines() as i32 - 1;
        let line = (cursor.line.0 + dr).clamp(top, bottom);
        let col = (cursor.column.0 as i32 + dc).clamp(0, self.size.columns as i32 - 1);
        let end = Point::new(Line(line), Column(col as usize));
        let moving_side = if dcol < 0 { Side::Left } else { Side::Right };
        if self.term.selection.is_none() {
            self.term.selection = Some(Selection::new(SelectionType::Simple, cursor, anchor_side));
        }
        if let Some(sel) = &mut self.term.selection {
            sel.update(end, moving_side);
        }
        true
    }

    /// Сбросить выделение.
    pub fn clear_selection(&mut self) {
        self.term.selection = None;
        self.sel_delta = None;
    }

    /// Текст выделения (для буфера обмена).
    pub fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string()
    }

    pub fn has_selection(&self) -> bool {
        self.term.selection.is_some()
    }

    /// Прокрутка видимой области (scrollback).
    pub fn scroll_display(&mut self, lines: i32) {
        use alacritty_terminal::grid::Scroll;
        if lines == 0 {
            return;
        }
        self.term.scroll_display(Scroll::Delta(lines));
    }

    /// Установить позицию прокрутки по доле [0.0 = верх, 1.0 = низ].
    pub fn set_scroll_ratio(&mut self, ratio: f32) {
        let history = self.term.grid().history_size();
        if history == 0 {
            return;
        }
        let r = ratio.clamp(0.0, 1.0);
        let target_offset = ((1.0 - r) * history as f32).round() as i32;
        let cur_offset = self.term.grid().display_offset() as i32;
        let delta = target_offset - cur_offset;
        if delta != 0 {
            self.scroll_display(delta);
        }
    }

    pub fn set_search_match(&mut self, m: Option<(i32, usize, usize)>) {
        self.search_match = m;
    }

    /// Найти все вхождения `query` (без учёта регистра) от свежих строк к старым.
    /// Возвращает (Line.0, col_start, char_len).
    pub fn find_matches(&self, query: &str) -> Vec<(i32, usize, usize)> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let grid = self.term.grid();
        let top = grid.topmost_line().0;
        let bot = grid.bottommost_line().0;
        let cols = self.size.columns;
        let mut out = Vec::new();

        for line_i in (top..=bot).rev() {
            let row = &grid[alacritty_terminal::index::Line(line_i)];
            let mut s = String::with_capacity(cols);
            let mut char_to_col = Vec::with_capacity(cols);
            for col in 0..cols {
                let c = row[alacritty_terminal::index::Column(col)].c;
                let ch = if c == '\0' { ' ' } else { c };
                s.push(ch);
                char_to_col.push(col);
            }
            let lower = s.to_lowercase();
            let q_chars = q.chars().count();
            let mut byte_idx = 0;
            while let Some(pos) = lower[byte_idx..].find(&q) {
                let start_byte = byte_idx + pos;
                let char_idx = lower[..start_byte].chars().count();
                if let Some(&col_start) = char_to_col.get(char_idx) {
                    out.push((line_i, col_start, q_chars));
                }
                byte_idx = start_byte + q.len();
            }
        }
        out
    }

    /// Прокрутить экран так, чтобы `line_i` был в видимой области.
    pub fn scroll_to_line(&mut self, line_i: i32) {
        use alacritty_terminal::grid::Scroll;
        let hist = self.term.grid().history_size() as i32;
        let half = (self.size.screen_lines as i32) / 2;
        let target_offset = (half - line_i).clamp(0, hist);
        let cur_offset = self.term.grid().display_offset() as i32;
        let delta = target_offset - cur_offset;
        if delta != 0 {
            self.term.scroll_display(Scroll::Delta(delta));
        }
    }

    /// (history_lines, display_offset, screen_lines) для отрисовки скроллбара.
    pub fn scroll_info(&self) -> (i32, i32, i32) {
        let g = self.term.grid();
        (
            g.history_size() as i32,
            g.display_offset() as i32,
            self.size.screen_lines as i32,
        )
    }

    pub fn scroll_to_bottom(&mut self) {
        use alacritty_terminal::grid::Scroll;
        self.term.scroll_display(Scroll::Bottom);
    }

    pub fn clear_scrollback(&mut self) {
        use alacritty_terminal::vte::ansi::{ClearMode, Handler};
        self.term.clear_screen(ClearMode::Saved);
    }

    /// Весь буфер (экран + история) как текст.
    pub fn dump_all_text(&self) -> String {
        let grid = self.term.grid();
        let top = grid.topmost_line().0;
        let bot = grid.bottommost_line().0;
        let cols = self.size.columns;
        let mut lines = Vec::with_capacity((bot - top + 1).max(0) as usize);
        for line_i in top..=bot {
            let row = &grid[alacritty_terminal::index::Line(line_i)];
            let mut s = String::with_capacity(cols);
            for col in 0..cols {
                let c = row[alacritty_terminal::index::Column(col)].c;
                s.push(if c == '\0' { ' ' } else { c });
            }
            lines.push(s.trim_end().to_string());
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// Снимок видимой области для рендера.
    pub fn render(&self) -> RenderModel {
        let content: RenderableContent<'_> = self.term.renderable_content();
        let columns = self.size.columns;
        let rows = self.size.screen_lines;
        let mut cells = vec![
            Cell {
                c: ' ',
                fg: palette(NamedColor::Foreground),
                bg: palette(NamedColor::Background),
                bold: false,
                underline: false,
                strikeout: false,
            };
            columns * rows
        ];
        let display_offset = content.display_offset;
        for indexed in content.display_iter {
            let point = &indexed.point;
            // Относительные линии: Line(0) = верх экрана; при прокрутке
            // вьюпорт уходит в Line(-offset), строка пикселей = line + offset.
            let row = point.line.0 + display_offset as i32;
            if row < 0 || (row as usize) >= rows {
                continue;
            }
            let row = row as usize;
            let cell = indexed.cell;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let fg = cell.fg;
            let bg = cell.bg;
            let bold = cell.flags.contains(Flags::BOLD);
            let dim = cell.flags.contains(Flags::DIM);
            let inverse = cell.flags.contains(Flags::INVERSE);
            let hidden = cell.flags.contains(Flags::HIDDEN);
            let (mut fg, mut bg) = (
                resolve(fg, content.colors, bold, dim, true),
                resolve(bg, content.colors, false, false, false),
            );
            if inverse {
                std::mem::swap(&mut fg, &mut bg);
            }
            if hidden {
                fg = bg;
            }
            // Выделение: синий фон, светлый текст.
            if let Some(range) = &content.selection {
                if range.contains_cell(&indexed, content.cursor.point, content.cursor.shape) {
                    bg = Rgb {
                        r: 0x2b,
                        g: 0x4a,
                        b: 0x6f,
                    };
                    if fg.r == bg.r && fg.g == bg.g && fg.b == bg.b {
                        fg = Rgb {
                            r: 0xe8,
                            g: 0xe8,
                            b: 0xe8,
                        };
                    }
                }
            }
            // Активное совпадение поиска: оранжевый фон, белый текст.
            if let Some((m_line, m_col, m_len)) = self.search_match {
                if point.line.0 == m_line && point.column.0 >= m_col && point.column.0 < m_col + m_len {
                    bg = Rgb { r: 0xb4, g: 0x53, b: 0x09 };
                    fg = Rgb { r: 0xff, g: 0xff, b: 0xff };
                }
            }
            cells[row * columns + point.column.0] = Cell {
                c: cell.c,
                fg,
                bg,
                bold,
                underline: cell
                    .flags
                    .intersects(Flags::UNDERLINE | Flags::DOUBLE_UNDERLINE),
                strikeout: cell.flags.contains(Flags::STRIKEOUT),
            };
        }
        let cursor_point = content.cursor.point;
        let cursor_shape = match content.cursor.shape {
            TermCursorShape::Block | TermCursorShape::HollowBlock => CursorShape::Block,
            TermCursorShape::Underline => CursorShape::Underline,
            TermCursorShape::Beam => CursorShape::Beam,
            TermCursorShape::Hidden => CursorShape::Hidden,
        };
        // Курсор в координатах вьюпорта: при прокрутке уезжает вниз и
        // рисуется только пока в пределах экрана.
        let cursor_row = cursor_point.line.0 + display_offset as i32;
        let cursor = if cursor_row >= 0 && (cursor_row as usize) < rows {
            (cursor_point.column.0, cursor_row as usize)
        } else {
            // Вне вьюпорта — screen.rs не нарисует (строка ≥ rows).
            (cursor_point.column.0, rows)
        };
        RenderModel {
            size: self.size,
            cells,
            cursor,
            cursor_shape,
        }
    }
}

/// Палитра 256 цветов (16 именованных + куб 6×6×6 + градации серого).
pub fn indexed_rgb(index: usize) -> Rgb {
    match index {
        0..=15 => {
            use NamedColor::*;
            let named = [
                Black,
                Red,
                Green,
                Yellow,
                Blue,
                Magenta,
                Cyan,
                White,
                BrightBlack,
                BrightRed,
                BrightGreen,
                BrightYellow,
                BrightBlue,
                BrightMagenta,
                BrightCyan,
                BrightWhite,
            ][index];
            palette(named)
        }
        16..=231 => {
            let i = index - 16;
            let steps = [0u8, 95, 135, 175, 215, 255];
            Rgb {
                r: steps[i / 36],
                g: steps[(i / 6) % 6],
                b: steps[i % 6],
            }
        }
        232..=255 => {
            let v = 8 + (index - 232) as u8 * 10;
            Rgb { r: v, g: v, b: v }
        }
        _ => palette(NamedColor::Foreground),
    }
}

/// Базовая палитра именованных цветов (схема alacritty по умолчанию).
pub fn palette(named: NamedColor) -> Rgb {
    use NamedColor::*;
    let (r, g, b) = match named {
        Black => (0x1d, 0x1f, 0x21),
        Red => (0xcc, 0x66, 0x66),
        Green => (0xb5, 0xbd, 0x68),
        Yellow => (0xf0, 0xc6, 0x74),
        Blue => (0x81, 0xa2, 0xbe),
        Magenta => (0xb2, 0x94, 0xbb),
        Cyan => (0x8a, 0xbe, 0xb7),
        White => (0xc5, 0xc8, 0xc6),
        BrightBlack => (0x66, 0x66, 0x66),
        BrightRed => (0xd5, 0x4e, 0x53),
        BrightGreen => (0xb9, 0xca, 0x4a),
        BrightYellow => (0xe7, 0xc5, 0x47),
        BrightBlue => (0x7a, 0xa6, 0xda),
        BrightMagenta => (0xc3, 0x97, 0xd8),
        BrightCyan => (0x70, 0xc0, 0xb1),
        BrightWhite => (0xea, 0xea, 0xea),
        Foreground => (0xd8, 0xd8, 0xd8),
        Background => (0x10, 0x14, 0x18),
        Cursor => (0xd8, 0xd8, 0xd8),
        DimBlack => (0x13, 0x14, 0x15),
        DimRed => (0x86, 0x43, 0x43),
        DimGreen => (0x77, 0x7c, 0x44),
        DimYellow => (0x9e, 0x82, 0x4c),
        DimBlue => (0x55, 0x6a, 0x77),
        DimMagenta => (0x75, 0x61, 0x7b),
        DimCyan => (0x5b, 0x8d, 0x82),
        DimWhite => (0x82, 0x82, 0x82),
        BrightForeground => (0xea, 0xea, 0xea),
        DimForeground => (0x82, 0x82, 0x82),
    };
    Rgb { r, g, b }
}

/// Разрешение цвета клетки: named/indexed/specified с поправками
/// BOLD (яркий вариант) и DIM (приглушённый).
fn resolve(color: Color, colors: &Colors, bold: bool, dim: bool, is_fg: bool) -> Rgb {
    match color {
        Color::Spec(rgb) => rgb,
        Color::Indexed(index) => {
            let base = colors[index as usize].unwrap_or_else(|| indexed_rgb(index as usize));
            adjust(base, bold, dim)
        }
        Color::Named(mut named) => {
            if dim {
                named = named.to_dim();
            }
            if bold && is_fg {
                named = named.to_bright();
            }
            colors[named].unwrap_or_else(|| palette(named))
        }
    }
}

fn adjust(base: Rgb, bold: bool, dim: bool) -> Rgb {
    if dim {
        return Rgb {
            r: base.r / 2,
            g: base.g / 2,
            b: base.b / 2,
        };
    }
    if bold {
        return Rgb {
            r: base.r.saturating_add(0x33),
            g: base.g.saturating_add(0x33),
            b: base.b.saturating_add(0x33),
        };
    }
    base
}

/// Точка в координатах (столбец, строка) для тестов.
#[allow(dead_code)]
pub fn point(line: i32, column: usize) -> Point<Line, Column> {
    Point {
        line: Line(line),
        column: Column(column),
    }
}
