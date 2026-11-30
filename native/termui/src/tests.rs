//! Тесты ядра и кодирования ввода.

use super::input::{encode, KeyCode, KeyInput};
use super::kernel::{KernelEvent, Size, TermKernel};

fn input(key: KeyCode, text: &str) -> KeyInput {
    KeyInput {
        key,
        text: text.into(),
        control: false,
        alt: false,
        shift: false,
    }
}

#[test]
fn feed_renders_text() {
    let mut kernel = TermKernel::new(Size {
        columns: 20,
        screen_lines: 5,
    });
    kernel.feed(b"hello");
    let model = kernel.render();
    assert_eq!(model.cell(0, 0).unwrap().c, 'h');
    assert_eq!(model.cell(1, 0).unwrap().c, 'e');
    assert_eq!(model.cell(0, 1).unwrap().c, ' ');
    assert_eq!(model.cursor, (5, 0));
}

#[test]
fn newline_and_color() {
    let mut kernel = TermKernel::new(Size {
        columns: 10,
        screen_lines: 4,
    });
    // Красный текст "ab", затем обычный "cd" на новой строке.
    kernel.feed(b"\x1b[31mab\r\n\x1b[0mcd");
    let model = kernel.render();
    assert_eq!(model.cell(0, 0).unwrap().c, 'a');
    assert_eq!(model.cell(0, 0).unwrap().fg, (0xcc, 0x66, 0x66).into_rgb());
    assert_eq!(model.cell(0, 1).unwrap().c, 'c');
    assert_eq!(model.cursor, (2, 1));
}

trait IntoRgb {
    fn into_rgb(self) -> alacritty_terminal::vte::ansi::Rgb;
}
impl IntoRgb for (u8, u8, u8) {
    fn into_rgb(self) -> alacritty_terminal::vte::ansi::Rgb {
        alacritty_terminal::vte::ansi::Rgb {
            r: self.0,
            g: self.1,
            b: self.2,
        }
    }
}

#[test]
fn inverse_video() {
    let mut kernel = TermKernel::new(Size {
        columns: 8,
        screen_lines: 2,
    });
    kernel.feed(b"\x1b[7mX");
    let model = kernel.render();
    let cell = model.cell(0, 0).unwrap();
    assert_eq!(cell.fg, (0x10, 0x14, 0x18).into_rgb());
    assert_eq!(cell.bg, (0xd8, 0xd8, 0xd8).into_rgb());
}

#[test]
fn scrollback_accumulates() {
    let mut kernel = TermKernel::new(Size {
        columns: 5,
        screen_lines: 3,
    });
    for _ in 0..10 {
        kernel.feed(b"line\r\n");
    }
    // 10 строк записано, видно 3 последних; курсор прижат к низу.
    let model = kernel.render();
    assert_eq!(model.cell(0, 0).unwrap().c, 'l');
    assert_eq!(model.cursor, (0, 2));
}

#[test]
fn scroll_display_shows_history() {
    let mut kernel = TermKernel::new(Size {
        columns: 5,
        screen_lines: 3,
    });
    for i in 0..10 {
        kernel.feed(format!("line{i}\r\n").as_bytes());
    }
    kernel.scroll_display(2);
    let model = kernel.render();
    // При display_offset=2 сверху видна строка line6.
    let top: String = (0..5).map(|c| model.cell(c, 0).unwrap().c).collect();
    assert!(top.starts_with("line6"), "top = {top}");
}

#[test]
fn resize_keeps_content() {
    let mut kernel = TermKernel::new(Size {
        columns: 10,
        screen_lines: 4,
    });
    kernel.feed(b"abc");
    kernel.resize(Size {
        columns: 20,
        screen_lines: 6,
    });
    let model = kernel.render();
    assert_eq!(model.cell(0, 0).unwrap().c, 'a');
    assert_eq!(model.size.columns, 20);
}

#[test]
fn pty_write_on_da_request() {
    // DA-запрос (ESC[c) требует ответа в PTY.
    let mut kernel = TermKernel::new(Size {
        columns: 10,
        screen_lines: 4,
    });
    kernel.feed(b"\x1b[c");
    let events = kernel.take_events();
    assert!(events
        .iter()
        .any(|e| matches!(e, KernelEvent::PtyWrite(text) if text == "\x1b[?6c")));
    // Очередь событий опустошена.
    assert!(kernel.take_events().is_empty());
}

#[test]
fn title_via_osc() {
    let mut kernel = TermKernel::new(Size {
        columns: 10,
        screen_lines: 4,
    });
    kernel.feed("\x1b]0;касса 42\x07".as_bytes());
    let events = kernel.take_events();
    assert!(events
        .iter()
        .any(|e| matches!(e, KernelEvent::Title(t) if t == "касса 42")));
}

#[test]
fn bell_event() {
    let mut kernel = TermKernel::new(Size {
        columns: 10,
        screen_lines: 4,
    });
    kernel.feed(b"\x07");
    let events = kernel.take_events();
    assert!(events.iter().any(|e| matches!(e, KernelEvent::Bell)));
}

#[test]
fn alt_screen_and_cursor_mode() {
    let mut kernel = TermKernel::new(Size {
        columns: 10,
        screen_lines: 4,
    });
    kernel.feed(b"\x1b[?1h\x1b[?1049h");
    assert!(kernel.term_state().app_cursor);
    kernel.feed(b"\x1b[?1l");
    assert!(!kernel.term_state().app_cursor);
}

#[test]
fn keys_plain() {
    assert_eq!(encode(&input(KeyCode::Enter, ""), false).unwrap(), b"\r");
    assert_eq!(
        encode(&input(KeyCode::Backspace, ""), false).unwrap(),
        b"\x7f"
    );
    assert_eq!(encode(&input(KeyCode::Tab, "\t"), false).unwrap(), b"\t");
    assert_eq!(encode(&input(KeyCode::Escape, ""), false).unwrap(), b"\x1b");
    assert_eq!(encode(&input(KeyCode::Up, ""), false).unwrap(), b"\x1b[A");
    assert_eq!(encode(&input(KeyCode::Up, ""), true).unwrap(), b"\x1bOA");
    assert_eq!(
        encode(&input(KeyCode::PageUp, ""), false).unwrap(),
        b"\x1b[5~"
    );
    assert_eq!(encode(&input(KeyCode::F(1), ""), false).unwrap(), b"\x1bOP");
    assert_eq!(
        encode(&input(KeyCode::F(5), ""), false).unwrap(),
        b"\x1b[15~"
    );
    assert_eq!(encode(&input(KeyCode::Char, "a"), false).unwrap(), b"a");
    assert_eq!(
        encode(&input(KeyCode::Char, "ж"), false).unwrap(),
        "ж".as_bytes()
    );
}

#[test]
fn keys_with_modifiers() {
    let mut ctrl_a = input(KeyCode::Char, "a");
    ctrl_a.control = true;
    assert_eq!(encode(&ctrl_a, false).unwrap(), vec![1u8]);

    let mut ctrl_up = input(KeyCode::Up, "");
    ctrl_up.control = true;
    assert_eq!(encode(&ctrl_up, false).unwrap(), b"\x1b[1;5A");

    let mut alt_x = input(KeyCode::Char, "x");
    alt_x.alt = true;
    assert_eq!(encode(&alt_x, false).unwrap(), b"\x1bx");

    let mut shift_tab = input(KeyCode::Tab, "");
    shift_tab.shift = true;
    assert_eq!(encode(&shift_tab, false).unwrap(), b"\x1b[Z");
}

#[test]
fn utf8_multibyte_across_chunks() {
    let mut kernel = TermKernel::new(Size {
        columns: 10,
        screen_lines: 2,
    });
    let text = "привет";
    let bytes = text.as_bytes();
    // Разрезаем посреди многобайтовой последовательности.
    kernel.feed(&bytes[..4]);
    kernel.feed(&bytes[4..]);
    let model = kernel.render();
    let row: String = (0..6).map(|c| model.cell(c, 0).unwrap().c).collect();
    assert_eq!(row, "привет");
}

#[test]
fn indexed_color_cube() {
    let rgb = super::kernel::indexed_rgb(196); // ярко-красный куб
    assert_eq!((rgb.r, rgb.g, rgb.b), (255, 0, 0));
    let rgb = super::kernel::indexed_rgb(244); // серый
    assert_eq!(rgb.r, rgb.g);
}

#[test]
fn selection_text_and_render() {
    let mut kernel = TermKernel::new(Size {
        columns: 10,
        screen_lines: 4,
    });
    kernel.feed(b"hello\r\nworld");
    // Выделение с (0,0) до (2,0) → "hel".
    kernel.start_selection(0, 0);
    kernel.update_selection(2, 0);
    assert_eq!(kernel.selection_text().as_deref(), Some("hel"));
    // В рендере клетки выделения имеют синий фон.
    let model = kernel.render();
    let sel = model.cell(0, 0).unwrap();
    assert_eq!((sel.bg.r, sel.bg.g, sel.bg.b), (0x2b, 0x4a, 0x6f));
    let off = model.cell(4, 0).unwrap();
    assert_eq!((off.bg.r, off.bg.g, off.bg.b), (0x10, 0x14, 0x18));
    // Снятие выделения возвращает обычный фон.
    kernel.clear_selection();
    assert!(!kernel.has_selection());
    let model = kernel.render();
    assert_eq!(
        (
            model.cell(0, 0).unwrap().bg.r,
            model.cell(0, 0).unwrap().bg.g,
            model.cell(0, 0).unwrap().bg.b
        ),
        (0x10, 0x14, 0x18)
    );
}

#[test]
fn selection_across_lines() {
    let mut kernel = TermKernel::new(Size {
        columns: 10,
        screen_lines: 4,
    });
    kernel.feed(b"hello\r\nworld");
    kernel.start_selection(3, 0); // "lo\r\nwo"
    kernel.update_selection(2, 1);
    let text = kernel.selection_text().unwrap();
    // alacritty склеивает переносы строк: "lo\r\nwo" или "lo\nwo".
    assert!(
        text.contains("lo") && text.contains("wo"),
        "text = {text:?}"
    );
}

#[test]
fn selection_with_scrollback() {
    let mut kernel = TermKernel::new(Size {
        columns: 10,
        screen_lines: 3,
    });
    for i in 0..10 {
        kernel.feed(format!("line{i}\r\n").as_bytes());
    }
    // Прокрутка вверх на 2: клик по верхней строке вьюпорта — line6.
    kernel.scroll_display(2);
    kernel.start_selection(0, 0);
    kernel.update_selection(4, 0);
    let text = kernel.selection_text().unwrap();
    assert!(text.starts_with("line6"), "text = {text:?}");
}

#[test]
fn keyboard_selection_from_cursor() {
    let mut kernel = TermKernel::new(Size {
        columns: 20,
        screen_lines: 4,
    });
    kernel.feed(b"hello world");
    // Shift+Right ×4: выделение от курсора (после 'd' — конец, левее не бывает)
    // Старт берёт курсор, расширение движется влево.
    kernel.keyboard_extend_selection(-3, 0);
    let text = kernel.selection_text().unwrap();
    assert!(text.contains("rl"), "text = {text:?}");
}
