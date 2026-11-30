//! SGR-таблицы — порт pyte.graphics (имена цветов как строки:
//! рендер CashControl ждёт "default"/имена/hex).

pub const FG_ANSI: &[(u32, &str)] = &[
    (30, "black"),
    (31, "red"),
    (32, "green"),
    (33, "brown"),
    (34, "blue"),
    (35, "magenta"),
    (36, "cyan"),
    (37, "white"),
    (39, "default"),
];

pub const BG_ANSI: &[(u32, &str)] = &[
    (40, "black"),
    (41, "red"),
    (42, "green"),
    (43, "brown"),
    (44, "blue"),
    (45, "magenta"),
    (46, "cyan"),
    (47, "white"),
    (49, "default"),
];

pub const FG_AIXTERM: &[(u32, &str)] = &[
    (90, "brightblack"),
    (91, "brightred"),
    (92, "brightgreen"),
    (93, "brightbrown"),
    (94, "brightblue"),
    (95, "brightmagenta"),
    (96, "brightcyan"),
    (97, "brightwhite"),
];

// pyte 0.8.2 содержит опечатку "bfightmagenta" в BG_AIXTERM[105] —
// паритет важнее правоты: повторяем дословно.
pub const BG_AIXTERM: &[(u32, &str)] = &[
    (100, "brightblack"),
    (101, "brightred"),
    (102, "brightgreen"),
    (103, "brightbrown"),
    (104, "brightblue"),
    (105, "bfightmagenta"),
    (106, "brightcyan"),
    (107, "brightwhite"),
];

/// (код, имя атрибута, значение) — порт pyte.graphics.TEXT.
pub const TEXT: &[(u32, &str, bool)] = &[
    (1, "bold", true),
    (3, "italics", true),
    (4, "underscore", true),
    (5, "blink", true),
    (7, "reverse", true),
    (9, "strikethrough", true),
    (22, "bold", false),
    (23, "italics", false),
    (24, "underscore", false),
    (25, "blink", false),
    (27, "reverse", false),
    (29, "strikethrough", false),
];

pub const FG_256: u32 = 38;
pub const BG_256: u32 = 48;

/// 256-палитра (hex "rrggbb") — первые 16, куб 6×6×6, оттенки серого.
pub fn fg_bg_256() -> Vec<String> {
    let mut out = Vec::with_capacity(256);
    let base16: [(u32, u32, u32); 16] = [
        (0x00, 0x00, 0x00),
        (0xcd, 0x00, 0x00),
        (0x00, 0xcd, 0x00),
        (0xcd, 0xcd, 0x00),
        (0x00, 0x00, 0xee),
        (0xcd, 0x00, 0xcd),
        (0x00, 0xcd, 0xcd),
        (0xe5, 0xe5, 0xe5),
        (0x7f, 0x7f, 0x7f),
        (0xff, 0x00, 0x00),
        (0x00, 0xff, 0x00),
        (0xff, 0xff, 0x00),
        (0x5c, 0x5c, 0xff),
        (0xff, 0x00, 0xff),
        (0x00, 0xff, 0xff),
        (0xff, 0xff, 0xff),
    ];
    for (r, g, b) in base16 {
        out.push(format!("{r:02x}{g:02x}{b:02x}"));
    }
    const VR: [u32; 6] = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
    for i in 0..216u32 {
        let r = VR[((i / 36) % 6) as usize];
        let g = VR[((i / 6) % 6) as usize];
        let b = VR[(i % 6) as usize];
        out.push(format!("{r:02x}{g:02x}{b:02x}"));
    }
    for i in 0..24u32 {
        let v = 8 + i * 10;
        out.push(format!("{v:02x}{v:02x}{v:02x}"));
    }
    out
}

pub fn lookup<'a>(table: &[(u32, &'a str)], code: u32) -> Option<&'a str> {
    table.iter().find(|&&(k, _)| k == code).map(|&(_, v)| v)
}
