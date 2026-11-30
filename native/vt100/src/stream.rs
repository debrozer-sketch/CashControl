//! Парсер escape-последовательностей — порт pyte.streams.Stream 0.8.2.
//!
//! Генератор-корутина pyte заменён явным автоматом. Таблицы
//! диспетчеризации соответствуют pyte.Stream (basic/escape/sharp/csi),
//! keypad `=`/`>` из кастомной escape-таблицы CashControl отдаётся
//! событием Keypad.

use crate::screen::Screen;

pub const ESC: char = '\x1b';
pub const BEL: char = '\x07';
pub const BS: char = '\x08';
pub const HT: char = '\x09';
pub const LF: char = '\n';
pub const VT: char = '\x0b';
pub const FF: char = '\x0c';
pub const CR: char = '\r';
pub const SO: char = '\x0e';
pub const SI: char = '\x0f';
pub const CAN: char = '\x18';
pub const SUB: char = '\x1a';
pub const NUL: char = '\x00';
pub const DEL: char = '\x7f';
pub const CSI_C1: char = '\u{9b}';
pub const OSC_C1: char = '\u{9d}';
pub const ST_C0: &str = "\x1b\\";
pub const ST_C1: char = '\u{9c}';

/// События верхнего уровня, которые pyte-экран отдал бы слушателю.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Title(String),
    Bell,
    WriteProcessInput(String),
    Keypad(bool),
    PrivateMode(u32, bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    Sharp,
    Charset(char),
    Csi,
    /// Сразу после CSI/ESC]: следующий символ — код OSC.
    OscIntro,
    Osc {
        code: char,
        param: String,
    },
    OscEsc {
        code: char,
        param: String,
    },
}

pub struct Stream {
    state: State,
    csi_params: Vec<u32>,
    csi_current: String,
    csi_private: bool,
    /// Следующий символ пропускается без действий (после `CSI ... $`).
    skip_next: bool,
}

const ALLOWED_IN_CSI: [char; 7] = [BEL, BS, HT, LF, VT, FF, CR];

impl Stream {
    pub fn new() -> Self {
        Stream {
            state: State::Ground,
            csi_params: Vec::new(),
            csi_current: String::new(),
            csi_private: false,
            skip_next: false,
        }
    }

    /// Прогнать один чанк вывода. Экран переключается снаружи
    /// (Emulator решает, primary или alternate активен).
    pub fn feed(&mut self, data: &str, screen: &mut Screen) -> Vec<Event> {
        let mut events = Vec::new();
        for ch in data.chars() {
            if self.skip_next {
                self.skip_next = false;
                continue;
            }
            self.step(ch, screen, &mut events);
        }
        events
    }

    fn step(&mut self, ch: char, screen: &mut Screen, events: &mut Vec<Event>) {
        // Клон, а не replace: ветки, которые остаются в своём состоянии
        // (накопление параметров CSI, тело OSC), не обязаны переписывать
        // self.state — он сохраняется до следующей явной смены.
        let state = self.state.clone();
        match state {
            State::Ground => self.ground(ch, screen, events),
            State::Escape => self.escape(ch, screen, events),
            State::Sharp => {
                self.state = State::Ground;
                if ch == '8' {
                    screen.alignment_display();
                }
            }
            State::Charset(mode) => {
                self.state = State::Ground;
                // pyte в UTF-8-режиме игнорирует выбор кодировки — noop.
                let _ = (mode, ch);
            }
            State::Csi => self.csi(ch, screen, events),
            State::OscIntro => {
                if ch == 'R' || ch == 'P' {
                    // Палитра не поддерживается — pyte молча ждёт
                    // терминатор? Нет: pyte сразу делает continue,
                    // пропуская OSC целиком (следующий символ — данные).
                    self.state = State::Ground;
                } else {
                    self.state = State::Osc {
                        code: ch,
                        param: String::new(),
                    };
                }
            }
            State::Osc { code, param } => {
                if ch == ESC {
                    self.state = State::OscEsc { code, param };
                } else if ch == ST_C1 || ch == BEL {
                    self.osc_finish(code, param, events);
                    self.state = State::Ground;
                } else {
                    self.state = State::Osc {
                        code,
                        param: param + &ch.to_string(),
                    };
                }
            }
            State::OscEsc { code, param } => {
                let composite = format!("{ESC}{ch}");
                if composite == ST_C0 {
                    self.osc_finish(code, param, events);
                    self.state = State::Ground;
                } else {
                    self.state = State::Osc {
                        code,
                        param: param + &composite,
                    };
                }
            }
        }
    }

    fn ground(&mut self, ch: char, screen: &mut Screen, events: &mut Vec<Event>) {
        if ch == ESC {
            self.state = State::Escape;
            return;
        }
        if ch == CSI_C1 {
            self.state = State::Csi;
            self.csi_params.clear();
            self.csi_current.clear();
            self.csi_private = false;
            return;
        }
        if ch == OSC_C1 {
            self.state = State::OscIntro;
            return;
        }
        if ch == NUL || ch == DEL {
            return;
        }
        match ch {
            BEL => events.push(Event::Bell),
            BS => screen.backspace(),
            HT => screen.tab(),
            LF | VT | FF => screen.linefeed(),
            CR => screen.carriage_return(),
            SO | SI => {} // игнор в UTF-8-режиме, как в pyte
            _ => screen.draw(&ch.to_string()),
        }
    }

    fn escape(&mut self, ch: char, screen: &mut Screen, events: &mut Vec<Event>) {
        match ch {
            '[' => {
                self.state = State::Csi;
                self.csi_params.clear();
                self.csi_current.clear();
                self.csi_private = false;
            }
            ']' => {
                self.state = State::OscIntro;
            }
            '#' => self.state = State::Sharp,
            '%' => self.state = State::Charset('%'),
            '(' | ')' => self.state = State::Charset(ch),
            '=' => {
                events.push(Event::Keypad(true));
                self.state = State::Ground;
            }
            '>' => {
                events.push(Event::Keypad(false));
                self.state = State::Ground;
            }
            'c' => {
                screen.reset();
                self.state = State::Ground;
            }
            'D' => {
                screen.index();
                self.state = State::Ground;
            }
            'E' => {
                screen.linefeed();
                self.state = State::Ground;
            }
            'M' => {
                screen.reverse_index();
                self.state = State::Ground;
            }
            'H' => {
                screen.set_tab_stop();
                self.state = State::Ground;
            }
            '7' => {
                screen.save_cursor();
                self.state = State::Ground;
            }
            '8' => {
                screen.restore_cursor();
                self.state = State::Ground;
            }
            _ => {
                // Неопознанные — как pyte.debug: noop.
                self.state = State::Ground;
            }
        }
    }

    fn csi(&mut self, ch: char, screen: &mut Screen, events: &mut Vec<Event>) {
        if ch == '?' {
            self.csi_private = true;
            return;
        }
        if ALLOWED_IN_CSI.contains(&ch) {
            // Внутри CSI управляющие символы исполняются немедленно
            // (поведение pyte).
            match ch {
                BEL => events.push(Event::Bell),
                BS => screen.backspace(),
                HT => screen.tab(),
                LF | VT | FF => screen.linefeed(),
                CR => screen.carriage_return(),
                _ => {}
            }
            return;
        }
        if ch == ' ' || ch == '>' {
            return; // Secondary DA не поддерживается, как в pyte.
        }
        if ch == CAN || ch == SUB {
            screen.draw(&ch.to_string());
            self.state = State::Ground;
            return;
        }
        if ch.is_ascii_digit() {
            self.csi_current.push(ch);
            return;
        }
        if ch == ';' {
            // Разделитель параметров: pyte копит дальше, CSI живёт.
            let value = self.csi_current.parse::<u32>().unwrap_or(0).min(9999);
            self.csi_params.push(value);
            self.csi_current.clear();
            return;
        }
        if ch == '$' {
            // XTerm-специфичные ESC]...$[a-z] — проглотить следующий.
            self.state = State::Ground;
            self.skip_next = true;
            return;
        }

        let value = self.csi_current.parse::<u32>().unwrap_or(0).min(9999);
        self.csi_params.push(value);
        let params = std::mem::take(&mut self.csi_params);
        let private = self.csi_private;
        self.csi_current.clear();
        self.csi_private = false;
        self.state = State::Ground;
        self.dispatch_csi(ch, &params, private, screen, events);
    }

    fn dispatch_csi(
        &mut self,
        ch: char,
        params: &[u32],
        private: bool,
        screen: &mut Screen,
        events: &mut Vec<Event>,
    ) {
        if private {
            match ch {
                'h' => {
                    screen.set_mode(params, true);
                    for &m in params {
                        events.push(Event::PrivateMode(m, true));
                    }
                }
                'l' => {
                    screen.reset_mode(params, true);
                    for &m in params {
                        events.push(Event::PrivateMode(m, false));
                    }
                }
                'c' => {} // private DA — noop, как в pyte
                _ => {}   // прочие private — noop (pyte.debug)
            }
            return;
        }
        match ch {
            '@' => screen.insert_characters(param(params, 0)),
            'A' => screen.cursor_up(nonzero(params, 0)),
            'B' | 'e' => screen.cursor_down(nonzero(params, 0)),
            'C' | 'a' => screen.cursor_forward(nonzero(params, 0)),
            'D' => screen.cursor_back(nonzero(params, 0)),
            'E' => screen.cursor_down1(nonzero(params, 0)),
            'F' => screen.cursor_up1(nonzero(params, 0)),
            'G' | '\'' => screen.cursor_to_column(param(params, 0)),
            'H' | 'f' => screen.cursor_position(param(params, 0), param(params, 1)),
            'J' => screen.erase_in_display(how(params, 0)),
            'K' => screen.erase_in_line(how(params, 0)),
            'L' => screen.insert_lines(nonzero(params, 0)),
            'M' => screen.delete_lines(nonzero(params, 0)),
            'P' => screen.delete_characters(nonzero(params, 0)),
            'X' => screen.erase_characters(nonzero(params, 0)),
            'd' => screen.cursor_to_line(param(params, 0)),
            'g' => screen.clear_tab_stop(how(params, 0)),
            'h' => screen.set_mode(params, false),
            'l' => screen.reset_mode(params, false),
            'm' => screen.select_graphic_rendition(params),
            'n' => screen.report_device_status(how(params, 0)),
            'r' => screen.set_margins(param(params, 0), param(params, 1)),
            'c' => screen.report_device_attributes(how(params, 0), false),
            _ => {} // неизвестные — noop (pyte.debug)
        }
    }

    fn osc_finish(&mut self, code: char, mut param: String, events: &mut Vec<Event>) {
        if code == 'R' || code == 'P' {
            return; // Палитра не поддерживается, как в pyte.
        }
        if param.starts_with(';') {
            param = param[1..].to_string();
        }
        if code == '0' || code == '1' {
            events.push(Event::Title(param.clone()));
        }
        if code == '2' {
            events.push(Event::Title(param));
        }
    }
}

impl Default for Stream {
    fn default() -> Self {
        Self::new()
    }
}

fn param(params: &[u32], index: usize) -> Option<usize> {
    params.get(index).map(|&v| v as usize).filter(|&v| v != 0)
}

/// Явный параметр-код (0 = отсутствие параметра), как pyte передаёт
/// how/mode-аргументы экранам.
fn how(params: &[u32], index: usize) -> u32 {
    params.get(index).copied().unwrap_or(0)
}

fn nonzero(params: &[u32], index: usize) -> Option<usize> {
    params.get(index).map(|&v| v as usize).filter(|&v| v != 0)
}
