//! Растеризация RenderModel в SharedPixelBuffer для Slint Image.

use alacritty_terminal::vte::ansi::Rgb;
use slint::{Rgb8Pixel, SharedPixelBuffer};

use crate::font::MonoFont;
use crate::kernel::{CursorShape, RenderModel};

fn pixel(rgb: Rgb) -> Rgb8Pixel {
    Rgb8Pixel {
        r: rgb.r,
        g: rgb.g,
        b: rgb.b,
    }
}

/// Растеризовать модель в буфер пикселей.
///
/// Ширина/высота буфера определяются шрифтом и размером экрана.
pub fn render_to_buffer(model: &RenderModel, font: &mut MonoFont) -> SharedPixelBuffer<Rgb8Pixel> {
    let cols = model.size.columns;
    let rows = model.size.screen_lines;
    let cell_w = font.cell_w;
    let cell_h = font.cell_h;
    let width = cols * cell_w;
    let height = rows * cell_h;
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(width as u32, height as u32);
    let stride = width;

    let pixels = buf.make_mut_slice();
    for row in 0..rows {
        for col in 0..cols {
            let Some(cell) = model.cell(col, row) else {
                continue;
            };
            let x0 = col * cell_w;
            let y0 = row * cell_h;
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
    }
    // Курсор: заливка клетки (или полоса), текст инвертированным цветом.
    if model.cursor_shape != CursorShape::Hidden {
        let (cx, cy) = model.cursor;
        if cx < cols && cy < rows {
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
    buf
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
    // Базовая линия клетки; ymin у fontdue — от baseline (вниз минус).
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
