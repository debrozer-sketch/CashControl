
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MouseMode {
    pub report_click: bool,
    pub report_drag: bool,
    pub report_motion: bool,
    pub sgr: bool,
    pub utf8: bool,
}

impl MouseMode {
    pub fn enabled(&self) -> bool {
        self.report_click || self.report_drag || self.report_motion
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

impl MouseButton {
    fn code(self) -> u8 {
        match self {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseEventKind {
    Down,
    Up,
    Move,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseInput {
    pub kind: MouseEventKind,
    pub button: Option<MouseButton>,
    pub col: usize,
    pub row: usize,
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
}

fn mouse_coordinate(out: &mut Vec<u8>, value: u32, utf8: bool) {
    if utf8 {
        let ch = char::from_u32(value).unwrap_or('\u{fffd}');
        let mut buf = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    } else {
        out.push(value as u8);
    }
}

pub fn encode_mouse(mode: &MouseMode, input: &MouseInput) -> Option<Vec<u8>> {
    if !mode.enabled() {
        return None;
    }
    let is_release = matches!(input.kind, MouseEventKind::Up);
    let base = match input.kind {
        MouseEventKind::Down | MouseEventKind::Up => input.button?.code(),
        MouseEventKind::Move => {
            if !mode.report_motion && !(mode.report_drag && input.button.is_some()) {
                return None;
            }
            input.button.map(MouseButton::code).unwrap_or(3).saturating_add(32)
        }
        MouseEventKind::WheelUp => 64,
        MouseEventKind::WheelDown => 65,
    };
    let mut modifiers = 0u8;
    if input.shift {
        modifiers = modifiers.saturating_add(4);
    }
    if input.alt {
        modifiers = modifiers.saturating_add(8);
    }
    if input.control {
        modifiers = modifiers.saturating_add(16);
    }
    let code = base.saturating_add(modifiers);
    let x = input.col.saturating_add(1);
    let y = input.row.saturating_add(1);
    if mode.sgr {
        let final_byte = if is_release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{final_byte}").into_bytes());
    }
    if x > 223 || y > 223 {
        return None;
    }
    let legacy_base = if is_release { 3 } else { base };
    let legacy_code = legacy_base.saturating_add(modifiers);
    let mut out = vec![0x1b, b'[', b'M'];
    mouse_coordinate(&mut out, u32::from(legacy_code.saturating_add(32)), mode.utf8);
    mouse_coordinate(&mut out, x as u32 + 32, mode.utf8);
    mouse_coordinate(&mut out, y as u32 + 32, mode.utf8);
    Some(out)
}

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

pub fn encode(input: &KeyInput, app_cursor: bool) -> Option<Vec<u8>> {
    use KeyCode::*;
    let ctrl = input.control;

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
                        return Some(encode_fn(n, input));
        }
        Char => None,
    };
    if let Some(seq) = seq {
        let bytes = seq.as_bytes().to_vec();
        if input.alt {
            let mut v = vec![0x1b];
            v.extend_from_slice(&bytes);
            return Some(v);
        }
        return Some(bytes);
    }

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
