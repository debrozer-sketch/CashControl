
use std::collections::HashMap;

use fontdue::{Font, FontSettings, Metrics};

pub struct MonoFont {
    font: Font,
    pub cell_w: usize,
    pub cell_h: usize,
    pub ascent: f32,
    size: f32,
    cache: HashMap<(char, bool), (Metrics, Vec<u8>)>,
}

impl MonoFont {
        pub fn from_bytes(bytes: &[u8], px: f32) -> Result<Self, String> {
        let font = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|e| format!("шрифт не разобран: {e}"))?;
                        let m = font.rasterize('M', px).0;
        let line = font
            .horizontal_line_metrics(px)
            .unwrap_or(fontdue::LineMetrics {
                ascent: px,
                descent: -px * 0.25,
                line_gap: 0.0,
                new_line_size: px * 1.25,
            });
        Ok(Self {
            font,
            cell_w: m.advance_width.ceil() as usize,
            cell_h: (line.ascent - line.descent) as usize,
            ascent: line.ascent,
            size: px,
            cache: HashMap::new(),
        })
    }

        pub fn glyph(&mut self, c: char, bold: bool) -> &(Metrics, Vec<u8>) {
        let key = (c, bold);
        let size = self.size;
        self.cache.entry(key).or_insert_with(|| {
                        let _ = bold;
            self.font.rasterize(c, size)
        })
    }

    pub fn size_px(&self) -> f32 {
        self.size
    }

        pub fn load_system(px: f32) -> Result<Self, String> {        let fonts_dir = std::env::var("WINDIR")
            .map(|w| format!("{w}\\Fonts"))
            .unwrap_or_else(|_| "C:\\Windows\\Fonts".into());
        for name in ["consola.ttf", "cour.ttf", "lucon.ttf", "vgafix.fon"] {
            let path = format!("{fonts_dir}\\{name}");
            if let Ok(bytes) = std::fs::read(&path) {
                match Self::from_bytes(&bytes, px) {
                    Ok(font) => return Ok(font),
                                        Err(_) => continue,
                }
            }
        }
        Err("моноширинный шрифт не найден (consola/cour/lucon)".into())
    }
}
