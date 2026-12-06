
use alacritty_terminal::vte::ansi::Rgb;
use slint::{Rgb8Pixel, SharedPixelBuffer};

use crate::font::MonoFont;
use crate::kernel::{CursorShape, RenderModel};

/// Построчный кеш растеризации: буфер живёт между кадрами,
/// перерисовываются только строки, чей хеш-стейт изменился.
pub struct ScreenRenderCache {
    width: usize,
    height: usize,
    rows: usize,
    buf: SharedPixelBuffer<Rgb8Pixel>,
    row_hashes: Vec<u64>,
}

impl ScreenRenderCache {
    pub fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            rows: 0,
            buf: SharedPixelBuffer::<Rgb8Pixel>::new(0, 0),
            row_hashes: Vec::new(),
        }
    }

    /// Сброс кеша (смена шрифта/зума/темы): следующая отрисовка — полная.
    pub fn reset(&mut self) {
        self.row_hashes = vec![u64::MAX; self.rows];
    }

    /// Растеризует модель в постоянный буфер, пропуская неизменённые строки.
    /// Возвращает копию буфера для slint::Image.
    pub fn render(&mut self, model: &RenderModel, font: &mut MonoFont) -> SharedPixelBuffer<Rgb8Pixel> {
        let cols = model.size.columns;
        let rows = model.size.screen_lines;
        let cell_w = font.cell_w;
        let cell_h = font.cell_h;
        let width = cols * cell_w;
        let height = rows * cell_h;

        if self.width != width || self.height != height || self.rows != rows {
            self.buf = SharedPixelBuffer::<Rgb8Pixel>::new(width as u32, height as u32);
            self.width = width;
            self.height = height;
            self.rows = rows;
            self.row_hashes = vec![u64::MAX; rows];
        }

        let new_hashes: Vec<u64> = (0..rows).map(|r| row_state_hash(model, r)).collect();
        let old_hashes = std::mem::replace(&mut self.row_hashes, new_hashes.clone());
        let stride = width;
        {
            let pixels = self.buf.make_mut_slice();
            for row in 0..rows {
                if old_hashes.get(row) == Some(&new_hashes[row]) {
                    continue;
                }
                rasterize_row(pixels, stride, model, font, row, cell_w, cell_h);
            }
        }
        self.buf.clone()
    }
}

fn fnv1a(feed: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *feed ^= *b as u64;
        *feed = feed.wrapping_mul(0x100000001b3);
    }
}

/// Хеш визуального стейта строки: все ячейки (символ, цвета, атрибуты)
/// плюс оверлей курсора, если он на этой строке.
fn row_state_hash(model: &RenderModel, row: usize) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let cols = model.size.columns;
    for col in 0..cols {
        match model.cell(col, row) {
            Some(cell) => {
                fnv1a(&mut h, &(cell.c as u32).to_le_bytes());
                fnv1a(&mut h, &[cell.fg.r, cell.fg.g, cell.fg.b]);
                fnv1a(&mut h, &[cell.bg.r, cell.bg.g, cell.bg.b]);
                let flags = (cell.bold as u8) | ((cell.underline as u8) << 1) | ((cell.strikeout as u8) << 2);
                fnv1a(&mut h, &[flags]);
            }
            None => fnv1a(&mut h, &[0xff, 0xff, 0xff, 0xff]),
        }
    }
    if model.cursor.1 == row && model.cursor_shape != CursorShape::Hidden {
        fnv1a(&mut h, &[0xC0, model.cursor_shape as u8]);
        fnv1a(&mut h, &(model.cursor.0 as u32).to_le_bytes());
    }
    h
}

fn rasterize_row(
    pixels: &mut [Rgb8Pixel],
    stride: usize,
    model: &RenderModel,
    font: &mut MonoFont,
    row: usize,
    cell_w: usize,
    cell_h: usize,
) {
    let cols = model.size.columns;
    let y0r = row * cell_h;
    for col in 0..cols {
        let Some(cell) = model.cell(col, row) else {
            continue;
        };
        let x0 = col * cell_w;
        let y0 = y0r;
        let (fg, bg) = (pixel(cell.fg), pixel(cell.bg));
        fill_rect(pixels, stride, x0, y0, cell_w, cell_h, bg);
        if cell.c != ' ' {
            draw_glyph(
                pixels,
                stride,
                font,
                GlyphDraw {
                    c: cell.c,
                    x0,
                    y0,
                    color: fg,
                    bold: cell.bold,
                },
            );
        }
        if cell.underline {
            fill_rect(
                pixels,
                stride,
                x0,
                y0 + cell_h.saturating_sub(2),
                cell_w,
                1,
                fg,
            );
        }
        if cell.strikeout {
            fill_rect(pixels, stride, x0, y0 + cell_h / 2, cell_w, 1, fg);
        }
    }
    // Оверлей курсора — часть стейта строки, покрыта row_state_hash.
    if model.cursor_shape != CursorShape::Hidden && model.cursor.1 == row && model.cursor.0 < cols {
        let (cx, cy) = model.cursor;
        let x0 = cx * cell_w;
        let y0 = cy * cell_h;
        match model.cursor_shape {
            CursorShape::Underline => {
                fill_rect(
                    pixels,
                    stride,
                    x0,
                    y0 + cell_h.saturating_sub(2),
                    cell_w,
                    2,
                    CURSOR,
                );
            }
            CursorShape::Beam => {
                fill_rect(pixels, stride, x0, y0, 2, cell_h, CURSOR);
            }
            _ => {
                let cell = model.cell(cx, cy);
                fill_rect(pixels, stride, x0, y0, cell_w, cell_h, CURSOR);
                if let Some(cell) = cell {
                    if cell.c != ' ' {
                        draw_glyph(
                            pixels,
                            stride,
                            font,
                            GlyphDraw {
                                c: cell.c,
                                x0,
                                y0,
                                color: pixel(cell.bg),
                                bold: cell.bold,
                            },
                        );
                    }
                }
            }
        }
    }
}

fn pixel(rgb: Rgb) -> Rgb8Pixel {
    Rgb8Pixel {
        r: rgb.r,
        g: rgb.g,
        b: rgb.b,
    }
}

const CURSOR: Rgb8Pixel = Rgb8Pixel {
    r: 0xb8,
    g: 0xc0,
    b: 0xc8,
};

struct GlyphDraw {
    c: char,
    x0: usize,
    y0: usize,
    color: Rgb8Pixel,
    bold: bool,
}

fn fill_rect(
    pixels: &mut [Rgb8Pixel],
    stride: usize,
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
    color: Rgb8Pixel,
) {
    let height = pixels.len() / stride;
    for y in y0..(y0 + h) {
        if y >= height {
            break;
        }
        let row = &mut pixels[y * stride..(y + 1) * stride];
        for px in row.iter_mut().skip(x0).take(w) {
            *px = color;
        }
    }
}

fn draw_glyph(pixels: &mut [Rgb8Pixel], stride: usize, font: &mut MonoFont, g: GlyphDraw) {
    let (metrics, coverage) = {
        let glyph = font.glyph(g.c, g.bold);
        (glyph.0, glyph.1.clone())
    };
    if metrics.width == 0 || metrics.height == 0 {
        return;
    }
    let height = pixels.len() / stride;
        let baseline = g.y0 as i32 + font.ascent as i32;
    let gx = g.x0 as i32 + metrics.xmin;
    let gy = baseline - metrics.ymin - metrics.height as i32;
    for row in 0..metrics.height {
        let py = gy + row as i32;
        if py < 0 || py >= height as i32 {
            continue;
        }
        let line = &mut pixels[py as usize * stride..(py as usize + 1) * stride];
        for col in 0..metrics.width {
            let alpha = coverage[row * metrics.width + col];
            if alpha == 0 {
                continue;
            }
            let px = gx + col as i32;
            if px < 0 || px >= stride as i32 {
                continue;
            }
            let p = &mut line[px as usize];
            p.r = blend(p.r, g.color.r, alpha);
            p.g = blend(p.g, g.color.g, alpha);
            p.b = blend(p.b, g.color.b, alpha);
        }
    }
}

fn blend(dst: u8, src: u8, alpha: u8) -> u8 {
    let a = alpha as u32;
    ((src as u32 * a + dst as u32 * (255 - a)) / 255) as u8
}
