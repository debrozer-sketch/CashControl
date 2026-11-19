//! Спайк: окно терминала, подключаемое к живой кассе через cc-ssh.
//!
//! Параметры подключения — переменные окружения:
//! TERMUI_HOST, TERMUI_PORT (22), TERMUI_LOGIN (tc), TERMUI_PASS.

use std::sync::{Arc, Mutex};

use slint::{ComponentHandle, SharedString};

use cc_ssh::session::AutoTrustGate;
use cc_ssh::{EventBus, PtyEvent, PtySession, SshSession};

use cc_termui::font::MonoFont;
use cc_termui::input::{encode, KeyCode, KeyInput};
use cc_termui::kernel::{Size, TermKernel};
use cc_termui::screen::render_to_buffer;

slint::include_modules!();

fn main() {
    let host = std::env::var("TERMUI_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port: u16 = std::env::var("TERMUI_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(22);
    let login = std::env::var("TERMUI_LOGIN").unwrap_or_else(|_| "tc".into());
    let pass = std::env::var("TERMUI_PASS").unwrap_or_default();

    let font = MonoFont::load_system(16.0).expect("моноширинный шрифт не найден");
    let cols = 100usize;
    let rows = 30usize;
    let kernel = TermKernel::new(Size { columns: cols, screen_lines: rows });

    let ui = TermWindow::new().expect("окно терминала");
    let (win_w, win_h) = (cols * font.cell_w, rows * font.cell_h + 26);
    ui.window().set_size(slint::PhysicalSize::new(win_w as u32, win_h as u32));

    let fonts: Arc<Mutex<MonoFont>> = Arc::new(Mutex::new(font));
    let kernels: Arc<Mutex<TermKernel>> = Arc::new(Mutex::new(kernel));
    let pty_slot: Arc<Mutex<Option<Arc<PtySession>>>> = Arc::new(Mutex::new(None));
    let ssh_slot: Arc<Mutex<Option<Arc<SshSession>>>> = Arc::new(Mutex::new(None));
    // Последняя скопированная строка: системный буфер ненадёжен
    // (между чтениями бывает пуст), держим свою копию.
    let last_copied: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let status = TermStatus {
        text: format!("подключение к {host}:{port}…").into(),
        connected: false,
    };
    ui.set_status(status);
    ui.set_cols(cols as i32);
    ui.set_rows(rows as i32);

    // --- Подключение в отдельном потоке с собственным tokio runtime.
    {
        let weak = ui.as_weak();
        let pty_slot = pty_slot.clone();
        let ssh_slot = ssh_slot.clone();
        let kernels = kernels.clone();
        let fonts = fonts.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(async move {
                let known_hosts = std::env::current_dir()
                    .map(|d| d.join("termui_known_hosts"))
                    .unwrap_or_else(|_| "termui_known_hosts".into());
                let (events, _rx) = EventBus::new(16);
                let ssh = Arc::new(SshSession::new(
                    host,
                    port,
                    login,
                    vec![pass],
                    known_hosts,
                    Arc::new(AutoTrustGate),
                    events,
                    std::time::Duration::from_secs(10),
                    std::time::Duration::from_secs(10),
                    2,
                    Some(std::time::Duration::from_secs(15)),
                    3,
                    std::time::Duration::from_millis(300),
                ));
                let connect_result = ssh.connect().await;
                let mut pty = None;
                let status_text = match &connect_result {
                    Ok(_) => match ssh.pty_open(100, 30, "xterm-256color").await {
                        Ok(session) => {
                            pty = Some(session);
                            format!("подключено: {}", ssh.host())
                        }
                        Err(e) => format!("ошибка pty: {e}"),
                    },
                    Err(e) => format!("ошибка подключения: {e}"),
                };
                *ssh_slot.lock().unwrap() = Some(ssh);
                let connected = pty.is_some();
                *pty_slot.lock().unwrap() = pty;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_status(TermStatus {
                            text: status_text.into(),
                            connected,
                        });
                    }
                });
            });
            // Runtime переживает функцию: читатель-таски russh живут в нём.
            std::mem::forget(rt);
        });
    }

    // --- Рисование: kernel → SharedPixelBuffer → Image.
    let weak = ui.as_weak();
    fn draw(
        weak: &slint::Weak<TermWindow>,
        fonts: &Mutex<MonoFont>,
        kernels: &Mutex<TermKernel>,
    ) {
        let Some(ui) = weak.upgrade() else { return };
        let model = kernels.lock().unwrap().render();
        let buf = render_to_buffer(&model, &mut fonts.lock().unwrap());
        ui.set_screen(slint::Image::from_rgb8(buf));
    }
    draw(&weak, &fonts, &kernels);

    // --- Poll-таймер 16 мс: pty → kernel, события ядра → pty/UI.
    {
        let weak = ui.as_weak();
        let pty_slot = pty_slot.clone();
        let kernels = kernels.clone();
        let fonts = fonts.clone();
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(16),
            move || {
                let mut kernel = kernels.lock().unwrap();
                let mut dirty = false;
                if let Some(pty) = pty_slot.lock().unwrap().clone() {
                    while let Some(event) = pty.poll() {
                        match event {
                            PtyEvent::Data(text) => {
                                kernel.feed(text.as_bytes());
                                dirty = true;
                            }
                            PtyEvent::Closed { exit_code, reason } => {
                                let msg = format!(
                                    "сессия закрыта (exit={:?}{})",
                                    exit_code,
                                    reason.map(|r| format!(", {r}")).unwrap_or_default()
                                );
                                pty.close();
                                if let Some(ui) = weak.upgrade() {
                                    ui.set_status(TermStatus {
                                        text: msg.into(),
                                        connected: false,
                                    });
                                }
                                break;
                            }
                        }
                    }
                }
                for event in kernel.take_events() {
                    use cc_termui::kernel::KernelEvent;
                    match event {
                        KernelEvent::PtyWrite(text) => {
                            if let Some(pty) = pty_slot.lock().unwrap().clone() {
                                pty.write(text.as_bytes());
                            }
                        }
                        KernelEvent::Title(title) => {
                            if let Some(ui) = weak.upgrade() {
                                let st = ui.get_status();
                                let text = if title.is_empty() {
                                    st.text.clone()
                                } else {
                                    SharedString::from(title)
                                };
                                ui.set_status(TermStatus { text, connected: st.connected });
                            }
                        }
                        KernelEvent::ClipboardStore(_text) => {
                            // OSC 52: спайк не пишет в буфер обмена.
                        }
                        KernelEvent::Wakeup | KernelEvent::Bell => {}
                    }
                }
                if dirty {
                    drop(kernel);
                    draw(&weak, &fonts, &kernels);
                }
            },
        );
        // Таймер должен жить всё время окна: утекаем Arc намеренно.
        std::mem::forget(timer);
    }

    // --- Клавиатура: Slint передаёт спец-клавиши как PUA-коды в text.
    {
        let kernels = kernels.clone();
        let pty_slot = pty_slot.clone();
        let last_copied = last_copied.clone();
        let weak = ui.as_weak();
        let fonts = fonts.clone();
        ui.on_key_input(move |e| {
            use slint::platform::Key;
            let debug_keys = std::env::var("TERMUI_DEBUG_KEYS").is_ok();
            let modifiers = e.modifiers;
            if debug_keys {
                log_key(&format!(
                    "key text={:?} ctrl={} alt={} shift={} repeat={}",
                    e.text.escape_unicode(),
                    modifiers.control,
                    modifiers.alt,
                    modifiers.shift,
                    e.repeat,
                ));
            }
            let ch = e.text.chars().next();
            let (code, text) = match ch {
                Some(c) if c == char::from(Key::Return) => (KeyCode::Enter, String::new()),
                Some(c) if c == char::from(Key::Backspace) => (KeyCode::Backspace, String::new()),
                Some(c) if c == char::from(Key::Tab) => (KeyCode::Tab, String::new()),
                Some(c) if c == char::from(Key::Escape) => (KeyCode::Escape, String::new()),
                Some(c) if c == char::from(Key::UpArrow) => (KeyCode::Up, String::new()),
                Some(c) if c == char::from(Key::DownArrow) => (KeyCode::Down, String::new()),
                Some(c) if c == char::from(Key::LeftArrow) => (KeyCode::Left, String::new()),
                Some(c) if c == char::from(Key::RightArrow) => (KeyCode::Right, String::new()),
                Some(c) if c == char::from(Key::Home) => (KeyCode::Home, String::new()),
                Some(c) if c == char::from(Key::End) => (KeyCode::End, String::new()),
                Some(c) if c == char::from(Key::PageUp) => (KeyCode::PageUp, String::new()),
                Some(c) if c == char::from(Key::PageDown) => (KeyCode::PageDown, String::new()),
                Some(c) if c == char::from(Key::Insert) => (KeyCode::Insert, String::new()),
                Some(c) if c == char::from(Key::Delete) => (KeyCode::Delete, String::new()),
                Some(c) if c == char::from(Key::F1) => (KeyCode::F(1), String::new()),
                Some(c) if c == char::from(Key::F2) => (KeyCode::F(2), String::new()),
                Some(c) if c == char::from(Key::F3) => (KeyCode::F(3), String::new()),
                Some(c) if c == char::from(Key::F4) => (KeyCode::F(4), String::new()),
                Some(c) if c == char::from(Key::F5) => (KeyCode::F(5), String::new()),
                Some(c) if c == char::from(Key::F6) => (KeyCode::F(6), String::new()),
                Some(c) if c == char::from(Key::F7) => (KeyCode::F(7), String::new()),
                Some(c) if c == char::from(Key::F8) => (KeyCode::F(8), String::new()),
                Some(c) if c == char::from(Key::F9) => (KeyCode::F(9), String::new()),
                Some(c) if c == char::from(Key::F10) => (KeyCode::F(10), String::new()),
                Some(c) if c == char::from(Key::F11) => (KeyCode::F(11), String::new()),
                Some(c) if c == char::from(Key::F12) => (KeyCode::F(12), String::new()),
                _ => {
                    let text = e.text.to_string();
                    match text.as_str() {
                        // Ctrl+C/V, приходящие как управляющие символы.
                        "\u{3}" => (KeyCode::Char, "c".into()),
                        "\u{16}" => (KeyCode::Char, "v".into()),
                        _ => {
                            let Some(c) = text.chars().next() else { return false };
                            let code = c as u32;
                            // Модификаторы и служебные PUA-коды на сервер
                            // не идут; отклоняем — Slint сам ведёт учёт
                            // модификаторов.
                            if code < 0x20 || code == 0x7f || (0xe000..=0xf8ff).contains(&code) {
                                return false;
                            }
                            (KeyCode::Char, text)
                        }
                    }
                }
            };
            let input = KeyInput {
                key: code,
                text,
                control: modifiers.control,
                alt: modifiers.alt,
                shift: modifiers.shift,
            };
            // Ctrl+C / Ctrl+Ins: копирование, только если есть выделение;
            // иначе обычный SIGINT через encode (\x03).
            if input.control && (code == KeyCode::Char && matches!(input.text.as_str(), "c" | "с")
                || code == KeyCode::Insert)
            {
                let copy = {
                    let kernel = kernels.lock().unwrap();
                    kernel.has_selection().then(|| kernel.selection_text()).flatten()
                };
                if debug_keys {
                    log_key(&format!("copy branch: has_text={}", copy.is_some()));
                }
                if let Some(text) = copy {
                    *last_copied.lock().unwrap() = Some(text.clone());
                    copy_to_clipboard(&text);
                    if debug_keys {
                        log_key(&format!("copied {} bytes (буфер + память)", text.len()));
                    }
                    // Паритет KiTTY: после копирования комбинацией
                    // выделение спадает — следующий Ctrl+C уже SIGINT.
                    kernels.lock().unwrap().clear_selection();
                    draw(&weak, &fonts, &kernels);
                    return true;
                }
            }
            // Ctrl+V / Shift+Ins: вставка из буфера (bracketed paste по режиму).
            if input.control && code == KeyCode::Char && matches!(input.text.as_str(), "v" | "м")
                || !input.control && input.shift && code == KeyCode::Insert
            {
                paste_from_clipboard(
                    &kernels,
                    &pty_slot,
                    &last_copied,
                    &fonts,
                    &weak,
                    debug_keys,
                );
                return true;
            }
            // Shift+стрелки — расширение выделения, на сервер не уходит.
            if input.shift && !input.control {
                let d = match code {
                    KeyCode::Up => Some((0, -1)),
                    KeyCode::Down => Some((0, 1)),
                    KeyCode::Left => Some((-1, 0)),
                    KeyCode::Right => Some((1, 0)),
                    _ => None,
                };
                if let Some((dx, dy)) = d {
                    kernels.lock().unwrap().keyboard_extend_selection(dx, dy);
                    let fonts = fonts.clone();
                    draw(&weak, &fonts, &kernels);
                    return true;
                }
            }
            let state = kernels.lock().unwrap().term_state();
            let Some(bytes) = encode(&input, state.app_cursor) else { return false };
            if let Some(pty) = pty_slot.lock().unwrap().clone() {
                pty.write(&bytes);
            }
            true
        });
    }

    // --- Скролл (scrollback).
    {
        let weak = ui.as_weak();
        let kernels = kernels.clone();
        let fonts = fonts.clone();
        ui.on_scroll_lines(move |lines| {
            kernels.lock().unwrap().scroll_display(lines);
            draw(&weak, &fonts, &kernels);
        });
    }

    // --- Ресайз окна → resize терминала + window_change серверу.
    {
        let weak = ui.as_weak();
        let kernels = kernels.clone();
        let fonts = fonts.clone();
        let pty_slot = pty_slot.clone();
        ui.on_size_changed(move || {
            let Some(size) = weak.upgrade().map(|ui| ui.window().size()) else { return };
            let (cell_w, cell_h) = {
                let font = fonts.lock().unwrap();
                (font.cell_w.max(1) as u32, font.cell_h.max(1) as u32)
            };
            let cols = (size.width / cell_w).max(10) as usize;
            let rows = (size.height.saturating_sub(26) / cell_h).max(5) as usize;
            let target = Size { columns: cols, screen_lines: rows };
            {
                let mut kernel = kernels.lock().unwrap();
                if kernel.size() == target {
                    return;
                }
                kernel.resize(target);
            }
            if let Some(pty) = pty_slot.lock().unwrap().clone() {
                pty.resize(cols as u32, rows as u32);
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_cols(cols as i32);
                ui.set_rows(rows as i32);
            }
            draw(&weak, &fonts, &kernels);
        });
    }

    // --- Мышь: выделение (drag), shift+клик — расширить, отпускание — копия.
    {
        let clamp_cell = |col: f32, row: f32, cols: usize, rows: usize| -> (usize, usize) {
            (
                (col.max(0.0) as usize).min(cols.saturating_sub(1)),
                (row.max(0.0) as usize).min(rows.saturating_sub(1)),
            )
        };
        let (k, f, w) = (kernels.clone(), fonts.clone(), ui.as_weak());
        // Клетка нажатия: клик без перетаскивания не пишет в буфер обмена
        // (иначе клик-фокус затирает внешний контент пустотой).
        let press_cell: Arc<Mutex<Option<(usize, usize)>>> = Arc::new(Mutex::new(None));
        ui.on_mouse_press({
            let press_cell = press_cell.clone();
            move |col, row, shift| {
                let (c, r) = {
                    let mut kernel = k.lock().unwrap();
                    let (cols, rows) = (kernel.size().columns, kernel.size().screen_lines);
                    let (c, r) = clamp_cell(col, row, cols, rows);
                    if shift {
                        kernel.update_selection(c, r);
                    } else {
                        kernel.start_selection(c, r);
                    }
                    (c, r)
                };
                *press_cell.lock().unwrap() = Some((c, r));
                // Guard ядра отпущен до отрисовки: draw берёт тот же мьютекс.
                draw(&w, &f, &k);
            }
        });
        let (k, f, w) = (kernels.clone(), fonts.clone(), ui.as_weak());
        ui.on_mouse_drag(move |col, row| {
            {
                let mut kernel = k.lock().unwrap();
                let (cols, rows) = (kernel.size().columns, kernel.size().screen_lines);
                let (c, r) = clamp_cell(col, row, cols, rows);
                kernel.update_selection(c, r);
            }
            draw(&w, &f, &k);
        });
        let k = kernels.clone();
        ui.on_mouse_release({
            let press_cell = press_cell.clone();
            move |col, row| {
                let mut kernel = k.lock().unwrap();
                let (cols, rows) = (kernel.size().columns, kernel.size().screen_lines);
                let (c, r) = clamp_cell(col, row, cols, rows);
                let same_cell = *press_cell.lock().unwrap() == Some((c, r));
                kernel.update_selection(c, r);
                if same_cell {
                    // Клик без выделения: снять выделение, буфер не трогать.
                    kernel.clear_selection();
                    return;
                }
                if let Some(text) = kernel.selection_text() {
                    if !text.is_empty() {
                        copy_to_clipboard(&text);
                    }
                }
            }
        });
        // ПКМ — вставка (паритет PuTTY/KiTTY).
        let (k, f, w) = (kernels.clone(), fonts.clone(), ui.as_weak());
        let pty_slot = pty_slot.clone();
        let last_copied = last_copied.clone();
        let debug_keys = std::env::var("TERMUI_DEBUG_KEYS").is_ok();
        ui.on_mouse_paste(move || {
            paste_from_clipboard(&k, &pty_slot, &last_copied, &f, &w, debug_keys);
        });
    }

    ui.run();
}

fn log_key(msg: &str) {
    use std::io::Write;
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("termui_keys.log")
    else {
        return;
    };
    let _ = writeln!(f, "{msg}");
}

/// Вставка из буфера (или последней копии) в PTY.
fn paste_from_clipboard(
    kernels: &Mutex<TermKernel>,
    pty_slot: &Mutex<Option<Arc<PtySession>>>,
    last_copied: &Mutex<Option<String>>,
    fonts: &Mutex<MonoFont>,
    weak: &slint::Weak<TermWindow>,
    debug_keys: bool,
) {
    if debug_keys {
        log_key("paste: entered");
    }
    // Системный буфер; пустой результат компенсируем своей последней копией.
    let from_clip = read_clipboard().filter(|t| !t.is_empty());
    let text = match from_clip {
        Some(text) => Some(text),
        None => {
            let fallback = last_copied.lock().unwrap().clone();
            if debug_keys {
                log_key(&format!("paste: clipboard пуст/недоступен, fallback={}", fallback.is_some()));
            }
            fallback
        }
    };
    let Some(text) = text else {
        if debug_keys {
            log_key("paste: нечего вставлять");
        }
        return;
    };
    if debug_keys {
        log_key(&format!("paste: вставляю {} байт", text.len()));
    }
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    let payload = {
        let kernel = kernels.lock().unwrap();
        if kernel.term_state().bracketed_paste {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text
        }
    };
    let written = pty_slot.lock().unwrap().as_ref().map(|p| {
        p.write(payload.as_bytes());
        p.is_alive()
    });
    if debug_keys {
        log_key(&format!("paste: pty записано, alive={written:?}"));
    }
    let _ = (fonts, weak);
}

#[cfg(windows)]
fn copy_to_clipboard(text: &str) {    use clipboard_win::formats;
    use clipboard_win::set_clipboard;
    // Буфер обмена Windows бывает занят другим процессом — повторяем.
    for _ in 0..10 {
        if set_clipboard(formats::Unicode, text).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

#[cfg(windows)]
fn read_clipboard() -> Option<String> {
    // Буфер может быть временно занят другим процессом — повторяем.
    for _ in 0..10 {
        match clipboard_win::get_clipboard_string() {
            Ok(text) => return Some(text),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(15)),
        }
    }
    None
}

#[cfg(not(windows))]
fn copy_to_clipboard(_text: &str) {}

#[cfg(not(windows))]
fn read_clipboard() -> Option<String> {
    None
}
