//! Клавиатура в стиле Far/WinSCP Commander.

use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::platform::Key;

use crate::app::*;

fn is(text: &str, k: Key) -> bool {
    let mut it = text.chars();
    it.next() == Some(char::from(k)) && it.next().is_none()
}

fn ru_to_en(c: char) -> char {
    match c {
        'ф' => 'a', 'и' => 'b', 'с' => 'c', 'в' => 'd', 'у' => 'e',
        'а' => 'f', 'п' => 'g', 'р' => 'h', 'ш' => 'i', 'о' => 'j',
        'л' => 'k', 'д' => 'l', 'ь' => 'm', 'т' => 'n', 'щ' => 'o',
        'з' => 'p', 'й' => 'q', 'к' => 'r', 'ы' => 's', 'е' => 't',
        'г' => 'u', 'м' => 'v', 'ц' => 'w', 'ч' => 'x', 'н' => 'y',
        'я' => 'z',
        other => other,
    }
}

/// Ctrl+буква: независимо от раскладки (RU/EN) и управляющих кодов.
fn ctrl_is(text: &str, letter: char) -> bool {
    let l = letter.to_ascii_lowercase();
    let code = (l as u8 - b'a' + 1) as char;
    let mut chars = text.chars();
    let Some(c) = chars.next() else { return false };
    if chars.next().is_some() {
        return false;
    }
    if c == code {
        return true;
    }
    let low = c.to_lowercase().next().unwrap_or(c);
    low == l || ru_to_en(low) == l
}

const PAGE: isize = 15;

impl App {
    pub fn fkey(self: &Rc<Self>, n: i32) {
        let z = self.active_zone();
        match n {
            2 => self.op_rename(z),
            3 => self.op_view(z),
            4 => self.op_edit(z),
            5 => self.op_copy_move(false),
            6 => self.op_copy_move(true),
            7 => self.op_mkdir(z),
            8 => self.op_delete(z),
            9 => self.op_props(z),
            10 => self.switch_zone(),
            11 => self.refresh(z),
            12 => {
                self.with_cur(z, |t| t.selected.clear());
                self.render_flags(z);
            }
            13 => self.toggle_hidden(z),
            14 => self.ui().invoke_open_filter(z as i32),
            _ => {}
        }
        self.ui().invoke_focus_main();
    }

    /// true — клавиша обработана.
    pub fn on_key(
        self: &Rc<Self>,
        text: &str,
        ctrl: bool,
        shift: bool,
        alt: bool,
        plain: bool,
    ) -> bool {
        if text.is_empty() || self.dialog_open() {
            return false;
        }
        let z = self.active_zone();

        // --- функциональные ---
        for (k, n) in [
            (Key::F2, 2),
            (Key::F3, 3),
            (Key::F4, 4),
            (Key::F5, 5),
            (Key::F6, 6),
            (Key::F7, 7),
            (Key::F8, 8),
            (Key::F9, 9),
        ] {
            if is(text, k) {
                if n == 6 && shift {
                    self.op_rename(z); // Shift+F6 — переименование, как в Far
                } else {
                    self.fkey(n);
                }
                return true;
            }
        }
        if is(text, Key::Tab) {
            if ctrl {
                self.cycle_tab(if shift { -1 } else { 1 });
            } else {
                self.switch_zone();
            }
            return true;
        }
        if is(text, Key::PageDown) && ctrl {
            self.cycle_tab(1);
            return true;
        }
        if is(text, Key::PageUp) && ctrl {
            self.cycle_tab(-1);
            return true;
        }
        if alt && is(text, Key::LeftArrow) {
            self.go_back(z);
            return true;
        }
        if alt && is(text, Key::RightArrow) {
            self.go_forward(z);
            return true;
        }
        if alt && is(text, Key::UpArrow) {
            self.go_up(z);
            return true;
        }
        if alt && is(text, Key::Return) {
            self.op_props(z);
            return true;
        }

        // --- Ctrl-комбинации ---
        if ctrl {
            if ctrl_is(text, 't') {
                self.tab_duplicate(z, self.st.borrow().zones[z].active);
                return true;
            }
            if ctrl_is(text, 'w') {
                let idx = self.st.borrow().zones[z].active;
                self.tab_close(z, idx);
                return true;
            }
            if ctrl_is(text, 'r') {
                self.refresh(z);
                return true;
            }
            if ctrl_is(text, 'h') {
                self.toggle_hidden(z);
                return true;
            }
            if ctrl_is(text, 'f') {
                self.ui().invoke_open_filter(z as i32);
                return true;
            }
            if ctrl_is(text, 'a') {
                self.with_cur(z, |t| t.select_all());
                self.render_flags(z);
                return true;
            }
            if ctrl_is(text, 'l') {
                self.ui().invoke_edit_address(z as i32);
                return true;
            }
            if ctrl_is(text, 'd') {
                self.add_favorite(z);
                return true;
            }
            if ctrl_is(text, 'n') {
                self.show_connections(z);
                return true;
            }
            if ctrl_is(text, 'u') {
                self.swap_panes();
                return true;
            }
            if ctrl_is(text, 'o') && shift {
                self.mirror_path();
                return true;
            }
            if ctrl_is(text, 'c') && shift {
                self.copy_path(z, true);
                return true;
            }
            if text == "=" {
                self.compare_panes();
                return true;
            }
            if text == " " {
                self.op_calc_size(z);
                return true;
            }
            return false;
        }
        if alt {
            return false;
        }

        // --- навигация и выделение ---
        if is(text, Key::UpArrow) || is(text, Key::DownArrow) {
            let d = if is(text, Key::UpArrow) { -1 } else { 1 };
            self.with_cur(z, |t| {
                t.quick.clear();
                t.move_cursor(d, shift);
            });
            self.render_flags(z);
            return true;
        }
        if is(text, Key::PageUp) || is(text, Key::PageDown) {
            let d = if is(text, Key::PageUp) { -PAGE } else { PAGE };
            self.with_cur(z, |t| t.move_cursor(d, shift));
            self.render_flags(z);
            return true;
        }
        if is(text, Key::Home) || is(text, Key::End) {
            let d = if is(text, Key::Home) {
                -1_000_000
            } else {
                1_000_000
            };
            self.with_cur(z, |t| t.move_cursor(d, shift));
            self.render_flags(z);
            return true;
        }
        if is(text, Key::Return) {
            self.open_cursor(z);
            return true;
        }
        if is(text, Key::Backspace) {
            let had_quick = self.with_cur(z, |t| !t.quick.is_empty()).unwrap_or(false);
            if had_quick {
                self.with_cur(z, |t| t.quick_backspace());
                self.render_flags(z);
            } else {
                self.go_up(z);
            }
            return true;
        }
        if is(text, Key::Delete) {
            self.op_delete(z);
            return true;
        }
        if is(text, Key::Insert) {
            self.with_cur(z, |t| t.toggle_and_advance());
            self.render_flags(z);
            return true;
        }
        if is(text, Key::Escape) {
            let did = self.with_cur(z, |t| {
                if !t.quick.is_empty() {
                    t.quick.clear();
                    true
                } else if !t.selected.is_empty() {
                    t.selected.clear();
                    true
                } else {
                    false
                }
            });
            self.render_flags(z);
            return did.unwrap_or(false);
        }

        // --- символы: быстрый поиск и маски ---
        let mut chars = text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return false;
        };
        if c.is_control() || !plain {
            return false;
        }
        let quick_empty = self.with_cur(z, |t| t.quick.is_empty()).unwrap_or(true);
        if c == ' ' && quick_empty {
            self.with_cur(z, |t| t.toggle_and_advance());
            self.render_flags(z);
            return true;
        }
        if quick_empty {
            match c {
                '+' => {
                    self.op_select_mask(z, true);
                    return true;
                }
                '-' => {
                    self.op_select_mask(z, false);
                    return true;
                }
                '*' => {
                    self.with_cur(z, |t| t.invert());
                    self.render_flags(z);
                    return true;
                }
                _ => {}
            }
        }
        // пауза > 1.2 с начинает новый запрос
        let now = Instant::now();
        let stale = self
            .st
            .borrow()
            .quick_at
            .map(|t| now.duration_since(t) > Duration::from_millis(1200))
            .unwrap_or(false);
        self.st.borrow_mut().quick_at = Some(now);
        self.with_cur(z, |t| {
            if stale {
                t.quick.clear();
            }
            t.type_ahead(c)
        });
        self.render_flags(z);
        true
    }
}
