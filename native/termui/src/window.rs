
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use slint::{ComponentHandle, SharedString};

use crate::font::MonoFont;
use crate::input::{
    encode, encode_mouse, KeyCode, KeyInput, MouseButton, MouseEventKind, MouseInput,
};
use crate::kernel::{Size, TermKernel};
use crate::screen::ScreenRenderCache;

slint::include_modules!();

use cc_ssh::session::AutoTrustGate;
use cc_ssh::{EventBus, HostKeyGate, PtyEvent, PtySession, SshConfig, SshSession, StrictGate};

pub struct TermParams {
    pub host: String,
    pub ssh_port: u16,
    pub login: String,
    pub passwords: Vec<String>,
    pub known_hosts: PathBuf,
    pub confirm_first_key: bool,
    pub theme: String,
}

struct TerminalShared {
    kernels: Arc<Mutex<TermKernel>>,
    pty_slot: Arc<Mutex<Option<Arc<PtySession>>>>,
    ssh_slot: Arc<Mutex<Option<Arc<SshSession>>>>,
    fonts: Arc<Mutex<MonoFont>>,
    font_px: Arc<Mutex<f32>>,
    last_copied: Arc<Mutex<Option<String>>>,
    snippets: Arc<Mutex<Vec<crate::snippets::Snippet>>>,
    snippets_file: PathBuf,
    hosts_file: PathBuf,
    weak: slint::Weak<TermWindow>,
    connect: Arc<Mutex<ConnectParams>>,
}

#[derive(Clone)]
struct ConnectParams {
    host: String,
    ssh_port: u16,
    login: String,
    passwords: Vec<String>,
    known_hosts: PathBuf,
    confirm_first_key: bool,
    theme: String,
}

const COLS: usize = 100;
const ROWS: usize = 30;

pub fn open_terminal_window(params: TermParams) -> Result<slint::Weak<TermWindow>, String> {
    let font = MonoFont::load_system(16.0).map_err(|e| format!("шрифт: {e}"))?;
    let start_font_px = font.size_px().round() as i32;
    let snippets_file = crate::snippets::snippets_path(&params.known_hosts);
    let snippets = crate::snippets::load_snippets(&snippets_file);
    let hosts_file = snippets_file.with_file_name("hosts.json");
    let kernel = TermKernel::new(Size {
        columns: COLS,
        screen_lines: ROWS,
    });

    let ui = TermWindow::new().map_err(|e| format!("окно терминала: {e}"))?;
    let (win_w, win_h) = (COLS * font.cell_w, ROWS * font.cell_h + 66);
    ui.window()
        .set_size(slint::PhysicalSize::new(win_w as u32, win_h as u32));
    ui.set_theme_name(params.theme.as_str().into());

    let shared = TerminalShared {
        kernels: Arc::new(Mutex::new(kernel)),
        pty_slot: Arc::new(Mutex::new(None)),
        ssh_slot: Arc::new(Mutex::new(None)),
        fonts: Arc::new(Mutex::new(font)),
        font_px: Arc::new(Mutex::new(16.0)),
        last_copied: Arc::new(Mutex::new(None)),
        snippets: Arc::new(Mutex::new(snippets)),
        snippets_file,
        hosts_file,
        weak: ui.as_weak(),
        connect: Arc::new(Mutex::new(ConnectParams {
            host: params.host,
            ssh_port: params.ssh_port,
            login: params.login,
            passwords: params.passwords,
            known_hosts: params.known_hosts,
            confirm_first_key: params.confirm_first_key,
            theme: params.theme,
        })),
    };
    ui.set_cols(COLS as i32);
    ui.set_rows(ROWS as i32);
    ui.set_ip(shared.connect.lock().unwrap().host.as_str().into());
    ui.set_font_size_px(start_font_px);

    let saved_hosts = load_host_ips(&shared.hosts_file);
    ui.set_hosts(slint::ModelRc::new(slint::VecModel::from(
        saved_hosts.iter().map(|h| h.as_str().into()).collect::<Vec<SharedString>>(),
    )));

    wire(&shared);
    let start_host = shared.connect.lock().unwrap().host.trim().to_string();
    if start_host.is_empty() {
        ui.set_status(TermStatus {
            text: "Выберите хост из списка или введите IP".into(),
            connected: false,
        });
        if !saved_hosts.is_empty() {
            ui.set_hosts_open(true);
        }
    } else {
        connect(&shared);
    }
    ui.show().ok();

            std::mem::forget(ui);
    Ok(shared.weak)
}

use cc_core::data_store;

fn load_host_ips(path: &std::path::Path) -> Vec<String> {
    data_store::load_host_ips(path)
}

fn save_host_ip(path: &std::path::Path, ip: &str) {
    let _ = data_store::upsert_host(path, ip, None);
}

fn connect(shared: &TerminalShared) {
    let (host, port) = {
        let c = shared.connect.lock().unwrap();
        (c.host.clone(), c.ssh_port)
    };
    let status = TermStatus {
        text: format!("подключение к {host}:{port}…").into(),
        connected: false,
    };
    if let Some(ui) = shared.weak.upgrade() {
        ui.set_status(status);
    }
    spawn_connect(
        &shared.connect,
        &shared.pty_slot,
        &shared.ssh_slot,
        &shared.kernels,
        &shared.fonts,
        &shared.weak,
    );
}

/// Кеш растеризации экрана: живёт всё время процесса (одно окно).
/// Постоянный пиксельный буфер + хеши строк: растеризуются только изменившиеся строки.
static RENDER_CACHE: std::sync::OnceLock<Mutex<ScreenRenderCache>> = std::sync::OnceLock::new();

fn render_cache() -> &'static Mutex<ScreenRenderCache> {
    RENDER_CACHE.get_or_init(|| Mutex::new(ScreenRenderCache::new()))
}

fn draw(weak: &slint::Weak<TermWindow>, fonts: &Mutex<MonoFont>, kernels: &Mutex<TermKernel>) {
    let Some(ui) = weak.upgrade() else { return };
    let (hist, off, state) = {
        let kernel = kernels.lock().unwrap();
        let (hist, off, _) = kernel.scroll_info();
        (hist, off, kernel.term_state())
    };
    let model = kernels.lock().unwrap().render();
    let buf = {
        let mut font = fonts.lock().unwrap();
        render_cache().lock().unwrap().render(&model, &mut font)
    };
    ui.set_screen(slint::Image::from_rgb8(buf));
    ui.set_history_lines(hist);
    ui.set_scroll_offset(off);
    ui.set_mouse_tracking(state.mouse.enabled());
}

fn send_mouse(
    kernels: &Mutex<TermKernel>,
    pty_slot: &Mutex<Option<Arc<PtySession>>>,
    col: f32,
    row: f32,
    kind: MouseEventKind,
    button: Option<MouseButton>,
    shift: bool,
    alt: bool,
    control: bool,
) {
    let kernel = kernels.lock().unwrap();
    let (cols, rows) = (kernel.size().columns, kernel.size().screen_lines);
    let c = (col.max(0.0) as usize).min(cols.saturating_sub(1));
    let r = (row.max(0.0) as usize).min(rows.saturating_sub(1));
    let state = kernel.term_state();
    let input = MouseInput {
        kind,
        button,
        col: c,
        row: r,
        shift,
        alt,
        control,
    };
    if let Some(bytes) = encode_mouse(&state.mouse, &input) {
        if let Some(pty) = pty_slot.lock().unwrap().clone() {
            pty.write(&bytes);
        }
    }
}

/// Обработка накопленных событий PTY + событий ядра + отрисовка.
/// Вызывается из UI-потока (invoke_from_event_loop) по уведомлению notifier'а.
fn process_pty_events(
    weak: &slint::Weak<TermWindow>,
    pty_slot: &Arc<Mutex<Option<Arc<PtySession>>>>,
    kernels: &Arc<Mutex<TermKernel>>,
    fonts: &Arc<Mutex<MonoFont>>,
) {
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
                    *pty_slot.lock().unwrap() = None;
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
        use crate::kernel::KernelEvent;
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
                    ui.set_status(TermStatus {
                        text,
                        connected: st.connected,
                    });
                }
            }
            KernelEvent::ClipboardStore(text) => {
                copy_to_clipboard(&text);
            }
            KernelEvent::Wakeup | KernelEvent::Bell => {}
        }
    }
    if dirty {
        drop(kernel);
        draw(weak, fonts, kernels);
    }
}

/// Фоновая задача: ждёт уведомлений PTY-нотифаера и пинает UI-поток.
/// Коалесцирование через pending_wake: пока UI не обработал прошлый пинок,
/// новые уведомления не плодят лишних задач — process_pty_events дочитает всё.
fn spawn_pty_watcher(
    pty: Arc<PtySession>,
    weak: slint::Weak<TermWindow>,
    pty_slot: Arc<Mutex<Option<Arc<PtySession>>>>,
    kernels: Arc<Mutex<TermKernel>>,
    fonts: Arc<Mutex<MonoFont>>,
) {
    let pending_wake = Arc::new(std::sync::atomic::AtomicBool::new(false));
    tokio::spawn(async move {
        let notifier = pty.notifier();
        loop {
            notifier.notified().await;
            if !pty.is_alive() {
                break;
            }
            if pending_wake.swap(true, std::sync::atomic::Ordering::AcqRel) {
                continue;
            }
            let (weak, pty_slot, kernels, fonts, pending) = (
                weak.clone(),
                pty_slot.clone(),
                kernels.clone(),
                fonts.clone(),
                pending_wake.clone(),
            );
            let _ = slint::invoke_from_event_loop(move || {
                pending.store(false, std::sync::atomic::Ordering::Release);
                process_pty_events(&weak, &pty_slot, &kernels, &fonts);
            });
        }
        // Финальный пинок: статус «сессия закрыта» гарантированно отрисовывается.
        let _ = slint::invoke_from_event_loop(move || {
            process_pty_events(&weak, &pty_slot, &kernels, &fonts);
        });
    });
}

fn relayout_terminal(
    weak: &slint::Weak<TermWindow>,
    fonts: &Mutex<MonoFont>,
    kernels: &Mutex<TermKernel>,
    pty_slot: &Mutex<Option<Arc<PtySession>>>,
) {
    let Some(size) = weak.upgrade().map(|ui| ui.window().size()) else {
        return;
    };
    let (cell_w, cell_h) = {
        let font = fonts.lock().unwrap();
        (font.cell_w.max(1) as u32, font.cell_h.max(1) as u32)
    };
    let cols = (size.width / cell_w).max(10) as usize;
    let rows = (size.height.saturating_sub(66) / cell_h).max(5) as usize;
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
    draw(weak, fonts, kernels);
}

fn apply_font_zoom(
    delta: i32,
    reset: bool,
    font_px: &Mutex<f32>,
    weak: &slint::Weak<TermWindow>,
    fonts: &Mutex<MonoFont>,
    kernels: &Mutex<TermKernel>,
    pty_slot: &Mutex<Option<Arc<PtySession>>>,
) {
    let next_px = {
        let mut px = font_px.lock().unwrap();
        let target = if reset { 16.0 } else { (*px + delta as f32).clamp(10.0, 28.0) };
        if (target - *px).abs() < 0.1 {
            return;
        }
        *px = target;
        target
    };
    if let Ok(new_font) = MonoFont::load_system(next_px) {
        *fonts.lock().unwrap() = new_font;
        render_cache().lock().unwrap().reset();
        if let Some(ui) = weak.upgrade() {
            ui.set_font_size_px(next_px.round() as i32);
        }
        relayout_terminal(weak, fonts, kernels, pty_slot);
    }
}

fn refresh_snippets_ui(
    weak: &slint::Weak<TermWindow>,
    items: &[crate::snippets::Snippet],
    filter: &str,
) {
    let Some(ui) = weak.upgrade() else { return };
    let q = filter.trim().to_lowercase();
    let model: Vec<TermSnippet> = items
        .iter()
        .filter(|s| {
            q.is_empty()
                || s.title.to_lowercase().contains(&q)
                || s.group.to_lowercase().contains(&q)
                || s.command.to_lowercase().contains(&q)
        })
        .map(|s| TermSnippet {
            id: s.id.as_str().into(),
            title: s.title.as_str().into(),
            group: s.group.as_str().into(),
            command: s.command.as_str().into(),
            auto_run: s.auto_run,
        })
        .collect();
    ui.set_snippets(slint::ModelRc::new(slint::VecModel::from(model)));
}

fn wire(shared: &TerminalShared) {
        let weak = shared.weak.clone();
    draw(&weak, &shared.fonts, &shared.kernels);

        {
        let kernels = shared.kernels.clone();
        let pty_slot = shared.pty_slot.clone();
        let last_copied = shared.last_copied.clone();
        let weak = shared.weak.clone();
        let fonts = shared.fonts.clone();
        let font_px = shared.font_px.clone();
        if let Some(ui) = shared.weak.upgrade() {
            ui.on_key_input(move |e| {
                use slint::platform::Key;
                let debug_keys = std::env::var("TERMUI_DEBUG_KEYS").is_ok();
                let modifiers = e.modifiers;
                                if e.modifiers.control
                    && e.modifiers.shift
                    && !e.modifiers.alt
                    && matches!(e.text.as_str(), "s" | "S" | "ы" | "Ы" | "\u{13}")
                {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_snippets_open(!ui.get_snippets_open());
                    }
                    return true;
                }
                                                if e.modifiers.control
                    && !e.modifiers.alt
                    && matches!(e.text.as_str(), "f" | "F" | "а" | "А" | "\u{6}")
                {
                    if let Some(ui) = weak.upgrade() {
                        ui.invoke_open_search();
                    }
                    return true;
                }
                                if e.modifiers.control
                    && e.modifiers.shift
                    && !e.modifiers.alt
                    && matches!(e.text.as_str(), "d" | "D" | "в" | "В" | "\u{4}")
                {
                    if let Some(ui) = weak.upgrade() {
                        ui.invoke_duplicate_session();
                    }
                    return true;
                }
                                if modifiers.control && !modifiers.alt {
                    match e.text.as_str() {
                        "=" | "+" => {
                            apply_font_zoom(1, false, &font_px, &weak, &fonts, &kernels, &pty_slot);
                            return true;
                        }
                        "-" => {
                            apply_font_zoom(-1, false, &font_px, &weak, &fonts, &kernels, &pty_slot);
                            return true;
                        }
                        "0" => {
                            apply_font_zoom(0, true, &font_px, &weak, &fonts, &kernels, &pty_slot);
                            return true;
                        }
                        _ => {}
                    }
                }
                if debug_keys {
                    log_key(&format!(
                        "key ctrl={} alt={} shift={} repeat={}",
                        modifiers.control, modifiers.alt, modifiers.shift, e.repeat,
                    ));
                }
                let ch = e.text.chars().next();
                let (code, text) = match ch {
                    Some(c) if c == char::from(Key::Return) => (KeyCode::Enter, String::new()),
                    Some(c) if c == char::from(Key::Backspace) => {
                        (KeyCode::Backspace, String::new())
                    }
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
                                                        "\u{3}" => (KeyCode::Char, "c".into()),
                            "\u{16}" => (KeyCode::Char, "v".into()),
                            _ => {
                                let Some(c) = text.chars().next() else {
                                    return false;
                                };
                                let code = c as u32;
                                                                                                                                if code < 0x20 || code == 0x7f || (0xe000..=0xf8ff).contains(&code)
                                {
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
                                                if input.control
                    && (code == KeyCode::Char && matches!(input.text.as_str(), "c" | "с")
                        || code == KeyCode::Insert)
                {
                    let copy = {
                        let kernel = kernels.lock().unwrap();
                        kernel
                            .has_selection()
                            .then(|| kernel.selection_text())
                            .flatten()
                    };
                    if let Some(text) = copy {
                        *last_copied.lock().unwrap() = Some(text.clone());
                        copy_to_clipboard(&text);
                                                                        kernels.lock().unwrap().clear_selection();
                        draw(&weak, &fonts, &kernels);
                        return true;
                    }
                }
                                if input.control
                    && code == KeyCode::Char
                    && matches!(input.text.as_str(), "v" | "м")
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
                        draw(&weak, &fonts, &kernels);
                        return true;
                    }
                }
                let state = kernels.lock().unwrap().term_state();
                let Some(bytes) = encode(&input, state.app_cursor) else {
                    return false;
                };
                if let Some(pty) = pty_slot.lock().unwrap().clone() {
                    pty.write(&bytes);
                }
                true
            });
        }
    }

        {
        let weak = shared.weak.clone();
        let kernels = shared.kernels.clone();
        let fonts = shared.fonts.clone();
        if let Some(ui) = shared.weak.upgrade() {
            ui.on_scroll_lines(move |lines| {
                kernels.lock().unwrap().scroll_display(lines);
                draw(&weak, &fonts, &kernels);
            });
        }
    }

        {
        let weak = shared.weak.clone();
        let kernels = shared.kernels.clone();
        let fonts = shared.fonts.clone();
        let pty_slot = shared.pty_slot.clone();
        if let Some(ui) = shared.weak.upgrade() {
            ui.on_size_changed(move || {
                relayout_terminal(&weak, &fonts, &kernels, &pty_slot);
            });
        }
    }

        {
        let weak = shared.weak.clone();
        let kernels = shared.kernels.clone();
        let fonts = shared.fonts.clone();
        let search_state = Arc::new(Mutex::new((Vec::<(i32, usize, usize)>::new(), 0usize)));
        fn apply_search_pos(
            weak: &slint::Weak<TermWindow>,
            fonts: &Mutex<MonoFont>,
            kernels: &Mutex<TermKernel>,
            st: &(Vec<(i32, usize, usize)>, usize),
        ) {
            let mut k = kernels.lock().unwrap();
            if let Some(&m) = st.0.get(st.1) {
                k.set_search_match(Some(m));
                k.scroll_to_line(m.0);
                if let Some(ui) = weak.upgrade() {
                    ui.set_search_status(format!("{} / {}", st.1 + 1, st.0.len()).into());
                }
            } else {
                k.set_search_match(None);
                if let Some(ui) = weak.upgrade() {
                    ui.set_search_status("0 / 0".into());
                }
            }
            drop(k);
            draw(weak, fonts, kernels);
        }
        if let Some(ui) = shared.weak.upgrade() {
            let weak = weak.clone();
            let kernels = kernels.clone();
            let fonts = fonts.clone();
            let search_state = search_state.clone();
            ui.on_search_changed(move |q| {
                let matches = kernels.lock().unwrap().find_matches(&q);
                let mut st = search_state.lock().unwrap();
                *st = (matches, 0);
                apply_search_pos(&weak, &fonts, &kernels, &st);
            });
        }
        if let Some(ui) = shared.weak.upgrade() {
            let weak = weak.clone();
            let kernels = kernels.clone();
            let fonts = fonts.clone();
            let search_state = search_state.clone();
            ui.on_search_step(move |dir| {
                let mut st = search_state.lock().unwrap();
                if st.0.is_empty() {
                    return;
                }
                st.1 = (st.1 as i32 + dir).rem_euclid(st.0.len() as i32) as usize;
                apply_search_pos(&weak, &fonts, &kernels, &st);
            });
        }
        if let Some(ui) = shared.weak.upgrade() {
            let weak = weak.clone();
            let kernels = kernels.clone();
            let fonts = fonts.clone();
            ui.on_search_close(move || {
                kernels.lock().unwrap().set_search_match(None);
                draw(&weak, &fonts, &kernels);
            });
        }
    }

        {
        let (w, f, k) = (
            shared.weak.clone(),
            shared.fonts.clone(),
            shared.kernels.clone(),
        );
        shared
            .weak
            .upgrade()
            .map(|ui| {
                ui.on_scroll_to_bottom(move || {
                    k.lock().unwrap().scroll_to_bottom();
                    draw(&w, &f, &k);
                });
            })
            .unwrap_or(());
        let (w, f, k) = (
            shared.weak.clone(),
            shared.fonts.clone(),
            shared.kernels.clone(),
        );
        shared
            .weak
            .upgrade()
            .map(|ui| {
                ui.on_clear_scrollback(move || {
                    k.lock().unwrap().clear_scrollback();
                    draw(&w, &f, &k);
                });
            })
            .unwrap_or(());
        let (w, k, connect_slot) = (
            shared.weak.clone(),
            shared.kernels.clone(),
            shared.connect.lock().unwrap().clone(),
        );
        shared
            .weak
            .upgrade()
            .map(|ui| {
                ui.on_save_log(move || {
                    let text = k.lock().unwrap().dump_all_text();
                    let host = connect_slot.host.clone();
                    let dir = std::env::current_dir()
                        .unwrap_or_else(|_| std::path::PathBuf::from("."))
                        .join("data")
                        .join("logs");
                    let _ = std::fs::create_dir_all(&dir);
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let path = dir.join(format!("term_{host}_{ts}.log"));
                    match std::fs::write(&path, text) {
                        Ok(_) => {
                            #[cfg(windows)]
                            let _ = std::process::Command::new("notepad").arg(&path).spawn();
                            if let Some(ui) = w.upgrade() {
                                ui.set_status(TermStatus {
                                    text: format!("Сохранено: {}", path.display()).into(),
                                    connected: ui.get_status().connected,
                                });
                            }
                        }
                        Err(e) => {
                            if let Some(ui) = w.upgrade() {
                                ui.set_status(TermStatus {
                                    text: format!("Ошибка сохранения: {e}").into(),
                                    connected: ui.get_status().connected,
                                });
                            }
                        }
                    }
                });
            })
            .unwrap_or(());
    }

        {
        let items = shared.snippets.lock().unwrap();
        refresh_snippets_ui(&shared.weak, &items, "");
    }
    if let Some(ui) = shared.weak.upgrade() {
        {
            let weak = shared.weak.clone();
            let snippets = shared.snippets.clone();
            ui.on_snippet_filter_changed(move |q| {
                let items = snippets.lock().unwrap();
                refresh_snippets_ui(&weak, &items, q.as_str());
            });
        }
        {
            let snippets = shared.snippets.clone();
            let pty_slot = shared.pty_slot.clone();
            let weak = shared.weak.clone();
            ui.on_snippet_run(move |id, with_enter| {
                let cmd_opt = snippets
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|s| s.id == id.as_str())
                    .map(|s| s.command.clone());
                if let Some(raw_cmd) = cmd_opt {
                    let host = weak
                        .upgrade()
                        .map(|u| u.get_ip().to_string())
                        .unwrap_or_default();
                    let mut payload = crate::snippets::expand_placeholders(&raw_cmd, &host);
                    if with_enter {
                        payload.push('\n');
                    }
                    if let Some(pty) = pty_slot.lock().unwrap().clone() {
                        pty.write(payload.as_bytes());
                    }
                }
            });
        }
        {
            let snippets = shared.snippets.clone();
            let path = shared.snippets_file.clone();
            let weak = shared.weak.clone();
            ui.on_snippet_add(move |title, group, command, auto_run| {
                let mut items = snippets.lock().unwrap();
                let next_id = format!(
                    "{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(items.len() as u128 + 1)
                );
                let grp = group.trim();
                items.push(crate::snippets::Snippet {
                    id: next_id,
                    title: title.trim().to_string(),
                    group: if grp.is_empty() { "Общие".into() } else { grp.to_string() },
                    command: command.trim().to_string(),
                    auto_run,
                });
                let _ = crate::snippets::save_snippets(&path, &items);
                let filter = weak
                    .upgrade()
                    .map(|u| u.get_snippet_filter().to_string())
                    .unwrap_or_default();
                refresh_snippets_ui(&weak, &items, &filter);
            });
        }
                {
            let snippets = shared.snippets.clone();
            let path = shared.snippets_file.clone();
            let weak = shared.weak.clone();
            ui.on_snippet_update(move |id, title, group, command, auto_run| {
                let mut items = snippets.lock().unwrap();
                if let Some(item) = items.iter_mut().find(|s| s.id == id.as_str()) {
                    let grp = group.trim();
                    item.title = title.trim().to_string();
                    item.group = if grp.is_empty() { "Общие".into() } else { grp.to_string() };
                    item.command = command.trim().to_string();
                    item.auto_run = auto_run;
                }
                let _ = crate::snippets::save_snippets(&path, &items);
                let filter = weak
                    .upgrade()
                    .map(|u| u.get_snippet_filter().to_string())
                    .unwrap_or_default();
                refresh_snippets_ui(&weak, &items, &filter);
            });
        }
        {
            let snippets = shared.snippets.clone();
            let path = shared.snippets_file.clone();
            let weak = shared.weak.clone();
            ui.on_snippet_delete(move |id| {
                let mut items = snippets.lock().unwrap();
                items.retain(|s| s.id != id.as_str());
                let _ = crate::snippets::save_snippets(&path, &items);
                let filter = weak
                    .upgrade()
                    .map(|u| u.get_snippet_filter().to_string())
                    .unwrap_or_default();
                refresh_snippets_ui(&weak, &items, &filter);
            });
        }
    }

        {
        let weak = shared.weak.clone();
        let kernels = shared.kernels.clone();
        let fonts = shared.fonts.clone();
        let pty_slot = shared.pty_slot.clone();
        let font_px = shared.font_px.clone();
        if let Some(ui) = shared.weak.upgrade() {
            ui.on_zoom_font(move |delta| {
                apply_font_zoom(delta, false, &font_px, &weak, &fonts, &kernels, &pty_slot);
            });
        }
    }

        {
        let clamp_cell = |col: f32, row: f32, cols: usize, rows: usize| -> (usize, usize) {
            (
                (col.max(0.0) as usize).min(cols.saturating_sub(1)),
                (row.max(0.0) as usize).min(rows.saturating_sub(1)),
            )
        };
        let (k, f, w) = (
            shared.kernels.clone(),
            shared.fonts.clone(),
            shared.weak.clone(),
        );
                        let press_cell: Arc<Mutex<Option<(usize, usize)>>> = Arc::new(Mutex::new(None));
        let click_state: Arc<Mutex<(Option<std::time::Instant>, Option<(usize, usize)>, u8)>> =
            Arc::new(Mutex::new((None, None, 1)));
        if let Some(ui) = shared.weak.upgrade() {
            let press_cell = press_cell.clone();
            let click_state = click_state.clone();
            ui.on_mouse_press(move |col, row, shift| {
                let (c, r) = {
                    let mut kernel = k.lock().unwrap();
                    let (cols, rows) = (kernel.size().columns, kernel.size().screen_lines);
                    let (c, r) = clamp_cell(col, row, cols, rows);

                    let count = {
                        let mut st = click_state.lock().unwrap();
                        let is_multi = !shift
                            && st.0
                                .map(|t| t.elapsed() < std::time::Duration::from_millis(400))
                                .unwrap_or(false)
                            && st.1
                                .map(|(pc, pr)| pr == r && pc.abs_diff(c) <= 1)
                                .unwrap_or(false);
                        let next = if is_multi { (st.2 % 3) + 1 } else { 1 };
                        *st = (Some(std::time::Instant::now()), Some((c, r)), next);
                        next
                    };

                    if shift {
                        kernel.update_selection(c, r);
                    } else if count == 2 {
                        kernel.start_semantic_selection(c, r);
                    } else if count == 3 {
                        kernel.start_line_selection(c, r);
                    } else {
                        kernel.start_selection(c, r);
                    }
                    (c, r)
                };
                *press_cell.lock().unwrap() = Some((c, r));
                                draw(&w, &f, &k);
            });
        }
        let (k, f, w) = (
            shared.kernels.clone(),
            shared.fonts.clone(),
            shared.weak.clone(),
        );
        if let Some(ui) = shared.weak.upgrade() {
            ui.on_mouse_drag(move |col, row| {
                {
                    let mut kernel = k.lock().unwrap();
                    let (cols, rows) = (kernel.size().columns, kernel.size().screen_lines);
                    let (c, r) = clamp_cell(col, row, cols, rows);
                    kernel.update_selection(c, r);
                }
                draw(&w, &f, &k);
            });
        }
        let (k, f, w) = (
            shared.kernels.clone(),
            shared.fonts.clone(),
            shared.weak.clone(),
        );
        if let Some(ui) = shared.weak.upgrade() {
            let press_cell = press_cell.clone();
            let click_state = click_state.clone();
            ui.on_mouse_release(move |col, row| {
                let mut should_redraw = false;
                {
                    let mut kernel = k.lock().unwrap();
                    let (cols, rows) = (kernel.size().columns, kernel.size().screen_lines);
                    let (c, r) = clamp_cell(col, row, cols, rows);
                    let same_cell = *press_cell.lock().unwrap() == Some((c, r));
                    let count = click_state.lock().unwrap().2;

                    if !same_cell {
                        kernel.update_selection(c, r);
                    }
                    if same_cell && count == 1 {
                                                kernel.clear_selection();
                        should_redraw = true;
                    } else if let Some(text) = kernel.selection_text() {
                        if !text.is_empty() {
                            copy_to_clipboard(&text);
                        }
                    }
                }
                if should_redraw {
                    draw(&w, &f, &k);
                }
            });
        }
                let (k, f, w) = (
            shared.kernels.clone(),
            shared.fonts.clone(),
            shared.weak.clone(),
        );
        let pty_slot = shared.pty_slot.clone();
        let last_copied = shared.last_copied.clone();
        let debug_keys = std::env::var("TERMUI_DEBUG_KEYS").is_ok();
        if let Some(ui) = shared.weak.upgrade() {
            ui.on_mouse_paste(move || {
                paste_from_clipboard(&k, &pty_slot, &last_copied, &f, &w, debug_keys);
            });
        }
    }

    {
        let k = shared.kernels.clone();
        let pty_slot = shared.pty_slot.clone();
        let mouse_button: Arc<Mutex<Option<MouseButton>>> = Arc::new(Mutex::new(None));
        if let Some(ui) = shared.weak.upgrade() {
            ui.on_mouse_report(move |col, row, kind, button, shift, control, alt| {
                let event_button = match button {
                    0 => Some(MouseButton::Left),
                    1 => Some(MouseButton::Middle),
                    2 => Some(MouseButton::Right),
                    _ => None,
                };
                let (event_kind, pressed) = match kind {
                    0 => {
                        *mouse_button.lock().unwrap() = event_button;
                        (MouseEventKind::Down, event_button)
                    }
                    1 => {
                        let state = *mouse_button.lock().unwrap();
                        *mouse_button.lock().unwrap() = None;
                        (MouseEventKind::Up, event_button.or(state))
                    }
                    _ => (MouseEventKind::Move, *mouse_button.lock().unwrap()),
                };
                send_mouse(
                    &k,
                    &pty_slot,
                    col,
                    row,
                    event_kind,
                    pressed,
                    shift,
                    alt,
                    control,
                );
            });
        }
    }

    {
        let k = shared.kernels.clone();
        let pty_slot = shared.pty_slot.clone();
        if let Some(ui) = shared.weak.upgrade() {
            ui.on_mouse_wheel(move |col, row, delta, shift, control, alt| {
                let kind = if delta > 0 {
                    MouseEventKind::WheelUp
                } else {
                    MouseEventKind::WheelDown
                };
                send_mouse(&k, &pty_slot, col, row, kind, None, shift, alt, control);
            });
        }
    }

        {
        let k = shared.kernels.clone();
        let f = shared.fonts.clone();
        let w = shared.weak.clone();
        if let Some(ui) = shared.weak.upgrade() {
            ui.on_scroll_to_ratio(move |ratio| {
                {
                    let mut kernel = k.lock().unwrap();
                    kernel.set_scroll_ratio(ratio);
                }
                draw(&w, &f, &k);
            });
        }
    }

        {
        let connect = shared.connect.clone();
        if let Some(ui) = shared.weak.upgrade() {
            ui.on_duplicate_session(move || {
                let c = connect.lock().unwrap().clone();
                let _ = open_terminal_window(TermParams {
                    host: c.host,
                    ssh_port: c.ssh_port,
                    login: c.login,
                    passwords: c.passwords,
                    known_hosts: c.known_hosts,
                    confirm_first_key: c.confirm_first_key,
                    theme: c.theme,
                });
            });
        }
    }

        {
        let (pty_slot, ssh_slot, weak) = (
            shared.pty_slot.clone(),
            shared.ssh_slot.clone(),
            shared.weak.clone(),
        );
        let connect_slot: Arc<Mutex<ConnectParams>> = shared.connect.clone();
        let hosts_file = shared.hosts_file.clone();
                if let Some(ui) = shared.weak.upgrade() {
            let connect_slot = connect_slot.clone();
            let pty_slot = pty_slot.clone();
            let ssh_slot = ssh_slot.clone();
            let kernels = shared.kernels.clone();
            let fonts = shared.fonts.clone();
            let weak = weak.clone();
            ui.on_connect_to(move |host| {
                let host = host.trim().to_string();
                if host.is_empty() {
                    return;
                }
                disconnect(&pty_slot, &ssh_slot);
                connect_slot.lock().unwrap().host = host.clone();
                if let Some(ui) = weak.upgrade() {
                    ui.set_ip(host.as_str().into());
                    ui.set_status(TermStatus {
                        text: format!("подключение к {host}…").into(),
                        connected: false,
                    });
                }
                save_host_ip(&hosts_file, &host);
                let hosts = load_host_ips(&hosts_file);
                if let Some(ui) = weak.upgrade() {
                    ui.set_hosts(slint::ModelRc::new(slint::VecModel::from(
                        hosts.iter().map(|h| h.as_str().into()).collect::<Vec<SharedString>>(),
                    )));
                }
                spawn_connect(&connect_slot, &pty_slot, &ssh_slot, &kernels, &fonts, &weak);
                if let Some(ui) = weak.upgrade() {
                    ui.invoke_focus_terminal();
                }
            });
        }
        if let Some(ui) = shared.weak.upgrade() {
            let connect_slot = connect_slot.clone();
            let pty_slot = pty_slot.clone();
            let ssh_slot = ssh_slot.clone();
            let kernels = shared.kernels.clone();
            let fonts = shared.fonts.clone();
            let weak = weak.clone();
            ui.on_reconnect(move || {
                let host = connect_slot.lock().unwrap().host.clone();
                disconnect(&pty_slot, &ssh_slot);
                if let Some(ui) = weak.upgrade() {
                    ui.set_status(TermStatus {
                        text: format!("подключение к {host}…").into(),
                        connected: false,
                    });
                }
                spawn_connect(&connect_slot, &pty_slot, &ssh_slot, &kernels, &fonts, &weak);
                if let Some(ui) = weak.upgrade() {
                    ui.invoke_focus_terminal();
                }
            });
        }
    }

            {
        let pty_slot = shared.pty_slot.clone();
        let ssh_slot = shared.ssh_slot.clone();
        if let Some(ui) = shared.weak.upgrade() {
            ui.window().on_close_requested(move || {
                disconnect(&pty_slot, &ssh_slot);
                slint::CloseRequestResponse::HideWindow
            });
        }
    }
}

fn disconnect(
    pty_slot: &Arc<Mutex<Option<Arc<PtySession>>>>,
    ssh_slot: &Arc<Mutex<Option<Arc<SshSession>>>>,
) {
    if let Some(pty) = pty_slot.lock().unwrap().take() {
        pty.close();
    }
    if let Some(ssh) = ssh_slot.lock().unwrap().take() {
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(async { ssh.disconnect().await });
        });
    }
}

fn spawn_connect(
    connect_slot: &Mutex<ConnectParams>,
    pty_slot: &Arc<Mutex<Option<Arc<PtySession>>>>,
    ssh_slot: &Arc<Mutex<Option<Arc<SshSession>>>>,
    kernels: &Arc<Mutex<TermKernel>>,
    fonts: &Arc<Mutex<MonoFont>>,
    weak: &slint::Weak<TermWindow>,
) {
    let (host, port, login, passwords, known_hosts, confirm_first_key) = {
        let c = connect_slot.lock().unwrap();
        (
            c.host.clone(),
            c.ssh_port,
            c.login.clone(),
            c.passwords.clone(),
            c.known_hosts.clone(),
            c.confirm_first_key,
        )
    };
    let (pty_slot, ssh_slot, weak, kernels, fonts) = (
        pty_slot.clone(),
        ssh_slot.clone(),
        weak.clone(),
        kernels.clone(),
        fonts.clone(),
    );
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(async move {
            let (events, _rx) = EventBus::new(16);
            let gate: Arc<dyn HostKeyGate> = if confirm_first_key {
                Arc::new(StrictGate)
            } else {
                Arc::new(AutoTrustGate)
            };
            let ssh = Arc::new(SshSession::new(
                SshConfig::host(host.clone())
                    .port(port)
                    .login(login)
                    .passwords(passwords)
                    .known_hosts(known_hosts)
                    .connect_timeout(std::time::Duration::from_secs(10))
                    .exec_timeout(std::time::Duration::from_secs(10))
                    .channel_limit(2)
                    .keepalive(Some(std::time::Duration::from_secs(15)), 3)
                    .auth_pause(std::time::Duration::from_millis(300)),
                gate,
                events,
            ));
            let connect_result = ssh.connect().await;
            let mut pty = None;
            let status_text = match &connect_result {
                Ok(_) => match ssh
                    .pty_open(COLS as u32, ROWS as u32, "xterm-256color")
                    .await
                {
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
            if let Some(session) = &pty {
                spawn_pty_watcher(
                    session.clone(),
                    weak.clone(),
                    pty_slot.clone(),
                    kernels.clone(),
                    fonts.clone(),
                );
            }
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
                std::mem::forget(rt);
    });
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
        let from_clip = read_clipboard().filter(|t| !t.is_empty());
    let text = match from_clip {
        Some(text) => Some(text),
        None => {
            let fallback = last_copied.lock().unwrap().clone();
            if debug_keys {
                log_key(&format!(
                    "paste: clipboard пуст/недоступен, fallback={}",
                    fallback.is_some()
                ));
            }
            fallback
        }
    };
    let Some(text) = text else { return };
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
    if let Some(pty) = pty_slot.lock().unwrap().clone() {
        pty.write(payload.as_bytes());
    }
    let _ = (fonts, weak);
}

pub(crate) fn read_clipboard() -> Option<String> {
    #[cfg(windows)]
    {
        for _ in 0..10 {
            match clipboard_win::get_clipboard_string() {
                Ok(text) => return Some(text),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(15)),
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
pub(crate) fn copy_to_clipboard(text: &str) {
    use clipboard_win::formats;
    use clipboard_win::set_clipboard;
    for _ in 0..10 {
        if set_clipboard(formats::Unicode, text).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

#[cfg(not(windows))]
pub(crate) fn copy_to_clipboard(_text: &str) {}
