//! Кодирование клавиатурного ввода в escape-последовательности
//! (паритет базовых раскладок PuTTY/xterm).

/// Состав нажатия: код клавиши, текст (Unicode) и модификаторы.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInput {
    pub key: KeyCode,
    pub text: String,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    Char,
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
}

/// Закодировать нажатие; None — клавиша не посылается на сервер.
pub fn encode(input: &KeyInput, app_cursor: bool) -> Option<Vec<u8>> {
    use KeyCode::*;
    let ctrl = input.control;

    // Функциональные и навигационные клавиши.
    let seq: Option<&str> = match input.key {
        Enter => Some("\r"),
        Backspace => Some("\x7f"),
        Tab => {
            if input.shift {
                Some("\x1b[Z")
            } else {
                Some("\t")
            }
        }
        Escape => Some("\x1b"),
        Insert => Some("\x1b[2~"),
        Delete => Some("\x1b[3~"),
        PageUp => Some("\x1b[5~"),
        PageDown => Some("\x1b[6~"),
        Home => Some(if app_cursor { "\x1bOH" } else { "\x1b[H" }),
        End => Some(if app_cursor { "\x1bOF" } else { "\x1b[F" }),
        Up | Down | Right | Left => {
            // Базовые последовательности; модификаторы — CSI 1;M<код>.
            let code = match input.key {
                Up => b"A",
                Down => b"B",
                Right => b"C",
                Left => b"D",
                _ => return None,
            };
            return Some(if ctrl || input.alt || input.shift {
                let m = modifier_param(input.control, input.alt, input.shift);
                format!("\x1b[1;{m}{}", code[0] as char).into_bytes()
            } else if app_cursor {
                format!("\x1bO{}", code[0] as char).into_bytes()
            } else {
                vec![0x1b, b'[', code[0]]
            });
        }
        F(n) => {
            // F1–F4: SS3 (или CSI с модификатором), F5–F12: CSI ~.
            return Some(encode_fn(n, input));
        }
        Char => None,
    };
    if let Some(seq) = seq {
        let mut bytes = seq.as_bytes().to_vec();
        if input.alt {
            let mut v = vec![0x1b];
            v.extend_from_slice(&bytes);
            return Some(v);
        }
        return Some(bytes);
    }

    // Печатные символы: Ctrl+буква → управляющий байт.
    if ctrl && !input.text.is_empty() {
        let c = input.text.chars().next().unwrap_or('\0');
        let code = match c.to_ascii_lowercase() {
            ' ' => 0u8,
            '@' => 0,
            '[' => 27,
            '\\' => 28,
            ']' => 29,
            '^' => 30,
            '_' => 31,
            '/' => 31,
            '?' => 127,
            c if c.is_ascii_alphabetic() => c as u8 - b'a' + 1,
            _ => return None,
        };
        let mut v = vec![code];
        if input.alt {
            v.insert(0, 0x1b);
        }
        return Some(v);
    }
    if input.text.is_empty() {
        return None;
    }
    let mut bytes = input.text.clone().into_bytes();
    if input.alt {
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

/// Параметр модификатора в CSI 1;M (xterm: 1+{1=shift,2=alt,4=ctrl}).
fn modifier_param(control: bool, alt: bool, shift: bool) -> u8 {
    let mut m = 1u8;
    if shift {
        m += 1;
    }
    if alt {
        m += 2;
    }
    if control {
        m += 4;
    }
    m
}

fn encode_fn(n: u8, input: &KeyInput) -> Vec<u8> {
    let seq: &str = match n {
        1 => "\x1bOP",
        2 => "\x1bOQ",
        3 => "\x1bOR",
        4 => "\x1bOS",
        5 => "\x1b[15~",
        6 => "\x1b[17~",
        7 => "\x1b[18~",
        8 => "\x1b[19~",
        9 => "\x1b[20~",
        10 => "\x1b[21~",
        11 => "\x1b[23~",
        12 => "\x1b[24~",
        _ => return Vec::new(),
    };
    let mut bytes = seq.as_bytes().to_vec();
    if input.control || input.alt || input.shift {
        let m = modifier_param(input.control, input.alt, input.shift);
        if n <= 4 {
            bytes = format!("\x1b[1;{m}P").into_bytes();
            // Номер функциональной клавиши в xterm для F1..F4 при
            // модификаторах остаётся P/Q/R/S.
            let code = match n {
                2 => b"Q",
                3 => b"R",
                4 => b"S",
                _ => b"P",
            };
            bytes = format!("\x1b[1;{m}{}", code[0] as char).into_bytes();
        } else {
            let tilde = match n {
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                12 => 24,
                _ => 15,
            };
            bytes = format!("\x1b[{tilde};{m}~").into_bytes();
        }
    }
    bytes
}
