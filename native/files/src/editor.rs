use std::collections::HashMap;
use fontdue::{Font, FontSettings, Metrics};
use slint::{Rgb8Pixel, SharedPixelBuffer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorFontKind {
    CourierNew,
    Consolas,
    Lucida,
}

impl EditorFontKind {
    pub fn next(self) -> Self {
        match self {
            Self::CourierNew => Self::Consolas,
            Self::Consolas => Self::Lucida,
            Self::Lucida => Self::CourierNew,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::CourierNew => "Courier New",
            Self::Consolas => "Consolas",
            Self::Lucida => "Lucida",
        }
    }
    fn file_name(self) -> &'static str {
        match self {
            Self::CourierNew => "cour.ttf",
            Self::Consolas => "consola.ttf",
            Self::Lucida => "lucon.ttf",
        }
    }
}

pub struct EditorFont {
    font: Font,
    pub cell_w: usize,
    pub cell_h: usize,
    pub ascent: f32,
    size: f32,
    cache: HashMap<char, (Metrics, Vec<u8>)>,
}

impl EditorFont {
    pub fn load(kind: EditorFontKind, px: f32) -> Result<Self, String> {
        let fonts_dir = std::env::var("WINDIR")
            .map(|w| format!("{w}\\Fonts"))
            .unwrap_or_else(|_| "C:\\Windows\\Fonts".into());
        let candidates = [kind.file_name(), "cour.ttf", "consola.ttf", "lucon.ttf"];
        for name in candidates {
            let path = format!("{fonts_dir}\\{name}");
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(font) = Font::from_bytes(bytes.as_slice(), FontSettings::default()) {
                    let m = font.rasterize('M', px).0;
                    let line = font.horizontal_line_metrics(px).unwrap_or(fontdue::LineMetrics {
                        ascent: px,
                        descent: -px * 0.25,
                        line_gap: 0.0,
                        new_line_size: px * 1.3,
                    });
                    return Ok(Self {
                        font,
                        cell_w: (m.advance_width.ceil() as usize).max(6),
                        cell_h: ((line.ascent - line.descent).ceil() as usize).max(12) + 3,
                        ascent: line.ascent,
                        size: px,
                        cache: HashMap::new(),
                    });
                }
            }
        }
        Err("Не найден системный моноширинный шрифт".into())
    }

    fn glyph(&mut self, c: char) -> &(Metrics, Vec<u8>) {
        let size = self.size;
        self.cache.entry(c).or_insert_with(|| self.font.rasterize(c, size))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SyntaxKind {
    Plain,
    Shell,
    Json,
    Xml,
    Props,
    Python,
    Sql,
}

impl SyntaxKind {
    pub fn from_filename(name: &str) -> Self {
        let low = name.to_ascii_lowercase();
        if low.ends_with(".sh") || low.ends_with(".bash") || low.ends_with(".cpy") {
            Self::Shell
        } else if low.ends_with(".json") {
            Self::Json
        } else if low.ends_with(".xml") || low.ends_with(".html") {
            Self::Xml
        } else if low.ends_with(".properties") || low.ends_with(".ini") || low.ends_with(".conf") || low.ends_with(".toml") {
            Self::Props
        } else if low.ends_with(".py") {
            Self::Python
        } else if low.ends_with(".sql") {
            Self::Sql
        } else {
            Self::Plain
        }
    }
}

pub struct CodeEditorState {
    pub lines: Vec<String>,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub scroll_line: usize,
    pub scroll_col: usize,
    pub syntax: SyntaxKind,
    pub font_kind: EditorFontKind,
    pub font_px: f32,
    pub font: Option<EditorFont>,
    pub undo: Vec<(Vec<String>, usize, usize)>,
    pub redo: Vec<(Vec<String>, usize, usize)>,
    pub sel_anchor: Option<(usize, usize)>,
}

impl CodeEditorState {
    pub fn new() -> Self {
        let font = EditorFont::load(EditorFontKind::CourierNew, 14.0).ok();
        Self {
            lines: vec![String::new()],
            cursor_line: 0,
            cursor_col: 0,
            scroll_line: 0,
            scroll_col: 0,
            syntax: SyntaxKind::Plain,
            font_kind: EditorFontKind::CourierNew,
            font_px: 14.0,
            font: font,
            undo: vec![],
            redo: vec![],
            sel_anchor: None,
        }
    }

    pub fn set_text(&mut self, text: &str, filename: &str) {
        self.lines = text.split('\n').map(|s| s.to_string()).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cursor_line = 0;
        self.cursor_col = 0;
        self.scroll_line = 0;
        self.scroll_col = 0;
        self.syntax = SyntaxKind::from_filename(filename);
        self.undo.clear();
        self.redo.clear();
        self.sel_anchor = None;
    }

    pub fn get_text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn reload_font(&mut self) {
        self.font = EditorFont::load(self.font_kind, self.font_px).ok();
    }

    fn push_undo(&mut self) {
        if self.undo.len() >= 100 {
            self.undo.remove(0);
        }
        self.undo.push((self.lines.clone(), self.cursor_line, self.cursor_col));
        self.redo.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some((lines, l, c)) = self.undo.pop() else { return false };
        self.redo.push((self.lines.clone(), self.cursor_line, self.cursor_col));
        self.lines = lines;
        self.cursor_line = l.min(self.lines.len().saturating_sub(1));
        self.cursor_col = c;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((lines, l, c)) = self.redo.pop() else { return false };
        self.undo.push((self.lines.clone(), self.cursor_line, self.cursor_col));
        self.lines = lines;
        self.cursor_line = l.min(self.lines.len().saturating_sub(1));
        self.cursor_col = c;
        true
    }

    fn byte_idx(s: &str, char_col: usize) -> usize {
        s.char_indices().nth(char_col).map(|(i, _)| i).unwrap_or(s.len())
    }

    pub fn insert_str(&mut self, s: &str) {
        self.push_undo();
        for ch in s.chars() {
            if ch == '\r' {
                continue;
            }
            if ch == '\n' {
                let line = &self.lines[self.cursor_line];
                let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
                let bi = Self::byte_idx(line, self.cursor_col);
                let tail = line[bi..].to_string();
                self.lines[self.cursor_line].truncate(bi);
                self.cursor_line += 1;
                let indent_len = indent.chars().count();
                self.lines.insert(self.cursor_line, format!("{indent}{tail}"));
                self.cursor_col = indent_len;
            } else {
                let line = &mut self.lines[self.cursor_line];
                let bi = Self::byte_idx(line, self.cursor_col);
                line.insert(bi, ch);
                self.cursor_col += 1;
            }
        }
    }

    pub fn backspace(&mut self) -> bool {
        if self.cursor_col > 0 {
            self.push_undo();
            let line = &mut self.lines[self.cursor_line];
            let bi = Self::byte_idx(line, self.cursor_col - 1);
            line.remove(bi);
            self.cursor_col -= 1;
            true
        } else if self.cursor_line > 0 {
            self.push_undo();
            let cur = self.lines.remove(self.cursor_line);
            self.cursor_line -= 1;
            self.cursor_col = self.lines[self.cursor_line].chars().count();
            self.lines[self.cursor_line].push_str(&cur);
            true
        } else {
            false
        }
    }

    pub fn delete(&mut self) -> bool {
        let len = self.lines[self.cursor_line].chars().count();
        if self.cursor_col < len {
            self.push_undo();
            let line = &mut self.lines[self.cursor_line];
            let bi = Self::byte_idx(line, self.cursor_col);
            line.remove(bi);
            true
        } else if self.cursor_line + 1 < self.lines.len() {
            self.push_undo();
            let next = self.lines.remove(self.cursor_line + 1);
            self.lines[self.cursor_line].push_str(&next);
            true
        } else {
            false
        }
    }

    pub fn move_cursor(&mut self, dl: isize, dc: isize, home: bool, end: bool, vis_rows: usize) {
        if dl != 0 {
            let nl = (self.cursor_line as isize + dl).clamp(0, self.lines.len() as isize - 1) as usize;
            self.cursor_line = nl;
        }
        let line_len = self.lines[self.cursor_line].chars().count();
        if home {
            self.cursor_col = 0;
        } else if end {
            self.cursor_col = line_len;
        } else if dc != 0 {
            self.cursor_col = (self.cursor_col as isize + dc).clamp(0, line_len as isize) as usize;
        } else {
            self.cursor_col = self.cursor_col.min(line_len);
        }
        if self.cursor_line < self.scroll_line {
            self.scroll_line = self.cursor_line;
        } else if self.cursor_line >= self.scroll_line + vis_rows.max(1) {
            self.scroll_line = self.cursor_line + 1 - vis_rows.max(1);
        }
    }

    pub fn ordered_selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let a = self.sel_anchor?;
        let b = (self.cursor_line, self.cursor_col);
        if a == b {
            return None;
        }
        Some(if a <= b { (a, b) } else { (b, a) })
    }

    pub fn selected_text(&self) -> Option<String> {
        let ((l1, c1), (l2, c2)) = self.ordered_selection()?;
        if l1 == l2 {
            let line = &self.lines[l1];
            let b1 = Self::byte_idx(line, c1);
            let b2 = Self::byte_idx(line, c2);
            return Some(line[b1..b2].to_string());
        }
        let mut out = String::new();
        let b1 = Self::byte_idx(&self.lines[l1], c1);
        out.push_str(&self.lines[l1][b1..]);
        for l in (l1 + 1)..l2 {
            out.push('\n');
            out.push_str(&self.lines[l]);
        }
        out.push('\n');
        let b2 = Self::byte_idx(&self.lines[l2], c2);
        out.push_str(&self.lines[l2][..b2]);
        Some(out)
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some(((l1, c1), (l2, c2))) = self.ordered_selection() else {
            return false;
        };
        self.push_undo();
        if l1 == l2 {
            let line = &mut self.lines[l1];
            let b1 = Self::byte_idx(line, c1);
            let b2 = Self::byte_idx(line, c2);
            line.replace_range(b1..b2, "");
        } else {
            let b1 = Self::byte_idx(&self.lines[l1], c1);
            let b2 = Self::byte_idx(&self.lines[l2], c2);
            let tail = self.lines[l2][b2..].to_string();
            self.lines[l1].truncate(b1);
            self.lines[l1].push_str(&tail);
            self.lines.drain((l1 + 1)..=l2);
        }
        self.cursor_line = l1;
        self.cursor_col = c1;
        self.sel_anchor = None;
        true
    }

    pub fn px_to_cell(&self, x_px: f32, y_px: f32, scale: f32) -> (usize, usize) {
        let Some(font) = self.font.as_ref() else {
            return (0, 0);
        };
        let cw = font.cell_w as f32;
        let ch = font.cell_h as f32;
        let digits = self.lines.len().max(1).to_string().len().max(3);
        let text_x0 = ((digits + 3) * font.cell_w) as f32;

        let line = (self.scroll_line + ((y_px * scale).max(0.0) / ch) as usize)
            .min(self.lines.len().saturating_sub(1));
        let raw_col = (((x_px * scale - text_x0).max(0.0)) / cw).round() as usize;
        let col = (self.scroll_col + raw_col).min(self.lines[line].chars().count());
        (line, col)
    }
}

/// Развернуть табуляцию в пробелы (без квадратов) с картой цветов токенов.
fn line_cells(line: &str, syn: SyntaxKind, dark: bool) -> Vec<(char, [u8; 3])> {
    let fg_def = if dark { [230, 237, 243] } else { [36, 41, 47] };
    let fg_com = if dark { [139, 148, 158] } else { [110, 119, 129] };
    let fg_str = if dark { [165, 214, 255] } else { [10, 48, 105] };
    let fg_kw  = if dark { [255, 123, 114] } else { [207, 34, 46] };
    let fg_key = if dark { [121, 192, 255] } else { [5, 80, 174] };
    let fg_num = if dark { [126, 231, 135] } else { [17, 99, 41] };

    let chars: Vec<char> = line.chars().collect();
    let mut colors = vec![fg_def; chars.len()];
    let trimmed = line.trim_start();

    // Комментарий на всю строку
    if matches!(syn, SyntaxKind::Shell | SyntaxKind::Python | SyntaxKind::Props) && trimmed.starts_with('#')
        || syn == SyntaxKind::Sql && trimmed.starts_with("--")
    {
        colors.fill(fg_com);
    } else {
        // Простая подсветка строк в кавычках, комментариев # и чисел
        let mut in_quote: Option<char> = None;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if let Some(q) = in_quote {
                colors[i] = fg_str;
                if c == '\\' && i + 1 < chars.len() {
                    i += 1;
                    colors[i] = fg_str;
                } else if c == q {
                    in_quote = None;
                }
                i += 1;
                continue;
            }
            if c == '"' || c == '\'' {
                in_quote = Some(c);
                colors[i] = fg_str;
                i += 1;
                continue;
            }
            if c == '#' && matches!(syn, SyntaxKind::Shell | SyntaxKind::Python) {
                for j in i..chars.len() {
                    colors[j] = fg_com;
                }
                break;
            }
            if c.is_ascii_digit() {
                colors[i] = fg_num;
            } else if syn == SyntaxKind::Props && c == '=' {
                for j in 0..i {
                    if !chars[j].is_whitespace() {
                        colors[j] = fg_key;
                    }
                }
            } else if syn == SyntaxKind::Xml && (c == '<' || c == '>') {
                colors[i] = fg_kw;
            }
            i += 1;
        }
        // Ключевые слова Shell / Python / SQL
        if matches!(syn, SyntaxKind::Shell | SyntaxKind::Python | SyntaxKind::Sql) {
            let kws: &[&str] = match syn {
                SyntaxKind::Shell => &["if", "then", "else", "elif", "fi", "for", "do", "done", "while", "function", "return", "echo", "export", "local"],
                SyntaxKind::Python => &["def", "class", "if", "elif", "else", "for", "while", "return", "import", "from", "as", "try", "except", "True", "False", "None"],
                SyntaxKind::Sql => &["SELECT", "FROM", "WHERE", "INSERT", "UPDATE", "DELETE", "JOIN", "AND", "OR", "ORDER", "BY", "LIMIT", "select", "from", "where"],
                _ => &[],
            };
            let mut start = 0;
            while start < chars.len() {
                if chars[start].is_alphanumeric() || chars[start] == '_' {
                    let mut end = start;
                    while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
                        end += 1;
                    }
                    let word: String = chars[start..end].iter().collect();
                    if kws.contains(&word.as_str()) && colors[start] == fg_def {
                        for j in start..end {
                            colors[j] = fg_kw;
                        }
                    }
                    start = end;
                } else {
                    start += 1;
                }
            }
        }
    }

    // Разворот \t в 4 пробела
    let mut out = Vec::with_capacity(chars.len());
    let mut col = 0;
    for (idx, &c) in chars.iter().enumerate() {
        if c == '\t' {
            let spaces = 4 - (col % 4);
            for _ in 0..spaces {
                out.push((' ', colors[idx]));
                col += 1;
            }
        } else {
            out.push((c, colors[idx]));
            col += 1;
        }
    }
    out
}

pub fn render_editor(
    state: &mut CodeEditorState,
    w_px: usize,
    h_px: usize,
    dark: bool,
    show_cursor: bool,
    find_query: &str,
    match_case: bool,
) -> SharedPixelBuffer<Rgb8Pixel> {
    let w = if w_px < 100 { 930 } else { w_px };
    let h = if h_px < 100 { 510 } else { h_px };
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(w as u32, h as u32);
    let bg = if dark { [13u8, 17, 23] } else { [255, 255, 255] };
    let gutter_bg = if dark { [22u8, 27, 34] } else { [246, 248, 250] };
    let gutter_fg = if dark { [110u8, 118, 129] } else { [140, 149, 159] };
    let cur_line_bg = if dark { [28u8, 33, 40] } else { [243, 246, 252] };
    let sel_bg = if dark { [38u8, 79, 120] } else { [180, 213, 254] };
    let find_bg = if dark { [99u8, 70, 20] } else { [255, 235, 130] };
    let sep = if dark { [48u8, 54, 61] } else { [208, 215, 222] };

    let pixels = buf.make_mut_slice();
    for p in pixels.iter_mut() {
        *p = Rgb8Pixel::new(bg[0], bg[1], bg[2]);
    }

    let sel = state.ordered_selection();
    let Some(font) = state.font.as_mut() else {
        return buf;
    };
    let cw = font.cell_w;
    let ch = font.cell_h;
    let digits = state.lines.len().max(1).to_string().len().max(3);
    let gutter_w = (digits + 2) * cw;

    // Фон gutter и разделитель
    for y in 0..h {
        let row_off = y * w;
        for x in 0..gutter_w.min(w) {
            pixels[row_off + x] = Rgb8Pixel::new(gutter_bg[0], gutter_bg[1], gutter_bg[2]);
        }
        if gutter_w < w {
            pixels[row_off + gutter_w] = Rgb8Pixel::new(sep[0], sep[1], sep[2]);
        }
    }

    let vis_rows = (h / ch).max(1);
    let q_low = if match_case { find_query.to_string() } else { find_query.to_lowercase() };

    for row in 0..vis_rows {
        let li = state.scroll_line + row;
        if li >= state.lines.len() {
            break;
        }
        let y0 = row * ch;
        let is_cur = li == state.cursor_line;

        if is_cur {
            for dy in 0..ch.min(h - y0) {
                let row_off = (y0 + dy) * w;
                for x in (gutter_w + 1)..w {
                    pixels[row_off + x] = Rgb8Pixel::new(cur_line_bg[0], cur_line_bg[1], cur_line_bg[2]);
                }
            }
        }

        // Номер строки в gutter
        let num_str = format!("{:>width$}", li + 1, width = digits);
        for (ci, c) in num_str.chars().enumerate() {
            draw_char(pixels, w, h, font, c, (ci + 1) * cw, y0, gutter_fg, gutter_bg);
        }

        // Текст строки
        let cells = line_cells(&state.lines[li], state.syntax, dark);
        let text_x0 = gutter_w + cw;
        for (col_idx, &(c, fg)) in cells.iter().enumerate().skip(state.scroll_col) {
            let screen_col = col_idx - state.scroll_col;
            let x0 = text_x0 + screen_col * cw;
            if x0 + cw >= w {
                break;
            }
            let cell_bg = if is_cur { cur_line_bg } else { bg };
            draw_char(pixels, w, h, font, c, x0, y0, fg, cell_bg);
        }

        // Подсветка поиска (если строка содержит query)
        if !q_low.is_empty() {
            let line_cmp = if match_case { state.lines[li].clone() } else { state.lines[li].to_lowercase() };
            let mut pos = 0;
            while let Some(rel) = line_cmp[pos..].find(&q_low) {
                let abs = pos + rel;
                let char_start = state.lines[li][..abs].chars().count();
                let char_len = find_query.chars().count();
                for sc in char_start..(char_start + char_len) {
                    if sc >= state.scroll_col {
                        let x0 = text_x0 + (sc - state.scroll_col) * cw;
                        if x0 + cw < w {
                            for dy in 0..ch.min(h - y0) {
                                let row_off = (y0 + dy) * w;
                                for dx in 0..cw {
                                    let p = &mut pixels[row_off + x0 + dx];
                                    p.r = ((p.r as u16 + find_bg[0] as u16) / 2) as u8;
                                    p.g = ((p.g as u16 + find_bg[1] as u16) / 2) as u8;
                                    p.b = ((p.b as u16 + find_bg[2] as u16) / 2) as u8;
                                }
                            }
                        }
                    }
                }
                pos = abs + q_low.len().max(1);
            }
        }

        // Подсветка выделения
        if let Some(((l1, c1), (l2, c2))) = sel {
            if li >= l1 && li <= l2 {
                let s0 = if li == l1 { c1 } else { 0 };
                let s1 = if li == l2 { c2 } else { cells.len() };
                for sc in s0..s1 {
                    if sc >= state.scroll_col {
                        let x0 = text_x0 + (sc - state.scroll_col) * cw;
                        if x0 + cw <= w {
                            for dy in 0..ch.min(h - y0) {
                                let row_off = (y0 + dy) * w;
                                for dx in 0..cw {
                                    let p = &mut pixels[row_off + x0 + dx];
                                    p.r = ((p.r as u16 + sel_bg[0] as u16) / 2) as u8;
                                    p.g = ((p.g as u16 + sel_bg[1] as u16) / 2) as u8;
                                    p.b = ((p.b as u16 + sel_bg[2] as u16) / 2) as u8;
                                }
                            }
                        }
                    }
                }
            }
        }

        // Курсор
        if show_cursor && is_cur && state.cursor_col >= state.scroll_col {
            let cx = text_x0 + (state.cursor_col - state.scroll_col) * cw;
            if cx + 2 < w {
                let cur_c = if dark { [255, 77, 157] } else { [37, 99, 235] };
                for dy in 1..(ch - 1).min(h - y0) {
                    let row_off = (y0 + dy) * w;
                    pixels[row_off + cx] = Rgb8Pixel::new(cur_c[0], cur_c[1], cur_c[2]);
                    pixels[row_off + cx + 1] = Rgb8Pixel::new(cur_c[0], cur_c[1], cur_c[2]);
                }
            }
        }
    }

    buf
}

fn draw_char(
    pixels: &mut [Rgb8Pixel],
    w: usize,
    h: usize,
    font: &mut EditorFont,
    c: char,
    x0: usize,
    y0: usize,
    fg: [u8; 3],
    bg: [u8; 3],
) {
    if c == ' ' {
        return;
    }
    let ascent = font.ascent;
    let (m, bmp) = font.glyph(c);
    let gx = x0 as isize + m.xmin as isize;
    let gy = y0 as isize + (ascent as isize - m.height as isize - m.ymin as isize);
    for dy in 0..m.height {
        let py = gy + dy as isize;
        if py < 0 || py >= h as isize {
            continue;
        }
        let row_off = py as usize * w;
        for dx in 0..m.width {
            let px = gx + dx as isize;
            if px < 0 || px >= w as isize {
                continue;
            }
            let a = ((bmp[dy * m.width + dx] as u16 * 4) / 3).min(255);
            if a == 0 {
                continue;
            }
            let inv = 255 - a;
            let idx = row_off + px as usize;
            pixels[idx] = Rgb8Pixel::new(
                ((fg[0] as u16 * a + bg[0] as u16 * inv) / 255) as u8,
                ((fg[1] as u16 * a + bg[1] as u16 * inv) / 255) as u8,
                ((fg[2] as u16 * a + bg[2] as u16 * inv) / 255) as u8,
            );
        }
    }
}
