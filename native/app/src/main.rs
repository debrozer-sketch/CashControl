// Не показывать консоль в release-сборке под Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod collect;
mod config;
mod keystore;
mod paths;
mod registry;
mod session;
mod sessions;
mod vnc;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

slint::include_modules!();

fn tab(ip: &str, status: &str) -> CashTab {
    CashTab { ip: ip.into(), status: status.into() }
}

fn info_row(r: &collect::UiRow) -> InfoRow {
    InfoRow {
        label: r.label.clone().into(),
        value: r.value.clone().into(),
        style: r.style.into(),
    }
}

/// Карточки одной вкладки (кэш для подмены при выборе вкладки).
struct TabCards {
    kassa: Vec<collect::UiRow>,
    hardware: Vec<collect::UiRow>,
    other: Vec<collect::UiRow>,
    cash_type: Option<&'static str>,
}

/// Состояние приложения; живёт в thread_local главного потока —
/// колбэки event loop и handle_event трогают только его.
struct VncRuntime {
    cmds: tokio::sync::mpsc::UnboundedSender<vnc::Cmd>,
    stop: tokio::sync::mpsc::UnboundedSender<()>,
    /// Сессия внешнего vncviewer: живёт своей жизнью, окно VncWindow не
    /// создаётся и State-события в показ не идут.
    external: bool,
    /// Поколение сессии: запаздывающий Closed прошлой сессии не гасит новую.
    gen: u64,
}

struct AppState {
    tabs: Rc<VecModel<CashTab>>,
    runtimes: HashMap<String, session::TabSession>,
    cards: HashMap<String, Rc<TabCards>>,
    /// Встроенный просмотр (кнопка «Подключить» внизу).
    vncs: HashMap<String, VncRuntime>,
    /// Отдельное окно/внешний клиент (кнопка «VNC» в тулбаре).
    vncw: HashMap<String, VncRuntime>,
    /// Счётчик поколений VNC-сессий.
    vnc_gen: u64,
    cfg: config::Settings,
    passwords: Vec<String>,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static VNC_WIN: RefCell<Option<slint::Weak<VncWindow>>> = const { RefCell::new(None) };
}

fn main() -> Result<(), slint::PlatformError> {
    std::panic::set_hook(Box::new(|info| {
        crate::vnc::dbg_log(&format!("PANIC: {info}"));
        let bt = std::backtrace::Backtrace::force_capture();
        crate::vnc::dbg_log(&format!("BACKTRACE: {bt}"));
    }));

    // Диагностика паник event loop: без консоли окно просто исчезает.
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("PANIC: {info}\nbacktrace:\n{:?}\n", std::backtrace::Backtrace::force_capture());
        eprintln!("{msg}");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true)
            .open(paths::data_dir().join("cc-app-panic.log"))
        {
            use std::io::Write;
            let _ = f.write_all(msg.as_bytes());
        }
    }));

    let ui = CashControlWindow::new()?;

    let cfg = config::load();
    let master_key = match keystore::load_master_key() {
        Ok(k) => Some(k),
        Err(e) => {
            None
        }
    };
    let passwords = master_key
        .as_ref()
        .map(|k| keystore::decrypt_passwords(&cfg.connection.ssh_passwords_encrypted, k))
        .unwrap_or_default();

    let tabs: Rc<VecModel<CashTab>> = Rc::new(VecModel::from(vec![]));
    ui.set_tabs(ModelRc::from(tabs.clone()));

    // Карточки и рантаймы вкладок — по IP.
    APP.with(|c| {
        *c.borrow_mut() = Some(AppState {
            tabs: tabs.clone(),
            runtimes: HashMap::new(),
            cards: HashMap::new(),
            vncs: HashMap::new(),
            vncw: HashMap::new(),
            vnc_gen: 0,
            cfg: cfg.clone(),
            passwords: passwords.clone(),
        });
    });

    // Восстановление вкладок (без автоконнекта: подключение по выбору).
    for ip in sessions::load() {
        tabs.push(tab(&ip, ""));
    }
    if tabs.row_count() > 0 {
        ui.set_active_index(tabs.row_count() as i32 - 1);
        let last_ip = tabs.row_data((tabs.row_count() - 1) as usize).unwrap().ip.to_string();
        connect_tab(&ui, &tabs, &last_ip);
    }

    // add-tab: вкладка + сразу подключение.
    ui.on_add_tab_requested({
        let tabs = tabs.clone();
        let weak = ui.as_weak();
        move |ip: SharedString| {
            let ip = ip.trim().replace(',', ".").to_string();
            if ip.is_empty() || find_tab(&tabs, &ip).is_some() {
                return;
            }
            tabs.push(tab(&ip, "slow"));
            if let Some(ui) = weak.upgrade() {
                ui.set_active_index(tabs.row_count() as i32 - 1);
            }
            save_sessions(&tabs);
            connect_tab(&weak.upgrade().unwrap(), &tabs, &ip);
        }
    });

    // tab-selected: подмена карточек из кэша; неподключённая вкладка — коннект.
    ui.on_tab_selected({
        let tabs = tabs.clone();
        let weak = ui.as_weak();
        move |i: i32| {
            let Some(t) = tabs.row_data(i as usize) else { return };
            let ip = t.ip.to_string();
            let is_connected = APP.with(|c| c.borrow().as_ref().unwrap().runtimes.contains_key(&ip));
            if !is_connected {
                connect_tab(&weak.upgrade().unwrap(), &tabs, &ip);
                return;
            }
            if let Some(c) = APP.with(|c| c.borrow().as_ref().unwrap().cards.get(&ip).cloned()) {
                apply_cards(&weak.upgrade().unwrap(), &c);
            } else if let Some(ui) = weak.upgrade() {
                clear_cards(&ui);
            }
        }
    });

    // close-tab: стоп-канал потоку, удаление из модели, сохранение списка.
    ui.on_close_tab_requested({
        let tabs = tabs.clone();
        let weak = ui.as_weak();
        move |i: i32| {
            if i < 0 || i as usize >= tabs.row_count() {
                return;
            }
            let ip = tabs.row_data(i as usize).unwrap().ip.to_string();
            if let Some(rt) = APP.with(|c| c.borrow_mut().as_mut().unwrap().runtimes.remove(&ip)) {
                let _ = rt.stop.send(());
            }
            if let Some(rt) = APP.with(|c| c.borrow_mut().as_mut().unwrap().vncs.remove(&ip)) {
                let _ = rt.stop.send(());
            }
            if let Some(rt) = APP.with(|c| c.borrow_mut().as_mut().unwrap().vncw.remove(&ip)) {
                let _ = rt.stop.send(());
            }
            if let Some(win) = VNC_WIN.with(|w| w.borrow().as_ref().and_then(|w| w.upgrade())) {
                win.hide().ok();
            }
            VNC_WIN.with(|w| *w.borrow_mut() = None);
            if let Some(ui) = weak.upgrade() {
                ui.set_vnc_has_frame(false);
                if let Some(model) = ui
                    .get_vnc_frames()
                    .as_any()
                    .downcast_ref::<slint::VecModel<slint::Image>>()
                {
                    model.set_vec(vec![]);
                }
            }
            APP.with(|c| c.borrow_mut().as_mut().unwrap().cards.remove(&ip));
            let active_before = weak.upgrade().map(|u| u.get_active_index()).unwrap_or(-1);
            let was_active = i == active_before;
            tabs.remove(i as usize);
            // Показ после закрытия: активной могла стать соседняя вкладка —
            // показываем её кэш; если закрыли последнюю — пустой экран.
            if let Some(ui) = weak.upgrade() {
                let last = tabs.row_count() as i32 - 1;
                let active = if active_before > i {
                    active_before - 1
                } else {
                    active_before
                }
                .clamp(-1, last);
                ui.set_active_index(active);
                let show = if active >= 0 {
                    tabs.row_data(active as usize).map(|t| t.ip.to_string())
                } else {
                    None
                };
                match show.and_then(|ip| {
                    APP.with(|c| c.borrow().as_ref().unwrap().cards.get(&ip).cloned())
                }) {
                    Some(c) => apply_cards(&ui, &c),
                    None => clear_cards(&ui),
                }
            }
            if let Some(ui) = weak.upgrade() {
                let last = tabs.row_count() as i32 - 1;
                let active = ui.get_active_index();
                // Последняя вкладка закрыта — пустой список: active = -1
                // (clamp паникует при min > max, поэтому last<0 отдельно).
                let next = if last < 0 {
                    -1
                } else if i < active {
                    active - 1
                } else {
                    active
                };
                ui.set_active_index(next.clamp(-1, last));
            }
            save_sessions(&tabs);
        }
    });

    ui.on_rename_tab_requested({
        let tabs = tabs.clone();
        move |i: i32, ip: SharedString| {
            if let Some(mut t) = tabs.row_data(i as usize) {
                t.ip = ip.trim().replace(',', ".").into();
                tabs.set_row_data(i as usize, t);
                save_sessions(&tabs);
            }
        }
    });

    // Живая замена запятых на точки в поле IP.
    ui.on_normalize_ip(|s| SharedString::from(s.replace(',', ".")));

    // Копировать IP (пункт контекстного меню).
    {
        let tabs = tabs.clone();
        ui.on_copy_ip(move |i: i32| {
            if let Some(t) = tabs.row_data(i.max(0) as usize) {
                #[cfg(windows)]
                {
                    let _ = clipboard_win::set(clipboard_win::formats::Unicode, t.ip.as_str());
                }
            }
        });
    }

    // Обновить данные: рестарт сессии вкладки (реколлект).
    {
        let tabs = tabs.clone();
        let weak = ui.as_weak();
        ui.on_refresh_tab(move |i: i32| {
            let Some(t) = tabs.row_data(i.max(0) as usize) else { return };
            let ip = t.ip.to_string();
            if let Some(rt) = APP.with(|c| c.borrow_mut().as_mut().unwrap().runtimes.remove(&ip)) {
                let _ = rt.stop.send(());
            }
            if let Some(rt) = APP.with(|c| c.borrow_mut().as_mut().unwrap().vncs.remove(&ip)) {
                let _ = rt.stop.send(());
            }
            if let Some(rt) = APP.with(|c| c.borrow_mut().as_mut().unwrap().vncw.remove(&ip)) {
                let _ = rt.stop.send(());
            }
            if let Some(win) = VNC_WIN.with(|w| w.borrow().as_ref().and_then(|w| w.upgrade())) {
                win.hide().ok();
            }
            VNC_WIN.with(|w| *w.borrow_mut() = None);
            if let Some(ui) = weak.upgrade() {
                ui.set_vnc_has_frame(false);
                if let Some(model) = ui
                    .get_vnc_frames()
                    .as_any()
                    .downcast_ref::<slint::VecModel<slint::Image>>()
                {
                    model.set_vec(vec![]);
                }
            }
            APP.with(|c| c.borrow_mut().as_mut().unwrap().cards.remove(&ip));
            if let Some(mut t) = tabs.row_data(i as usize) {
                t.status = "slow".into();
                tabs.set_row_data(i as usize, t);
            }
            if let Some(ui) = weak.upgrade() {
                let ui2 = ui.clone_strong();
                let ip2 = ip;
                connect_tab(&ui2, &tabs, &ip2);
                if ui.get_active_index() == i {
                    clear_cards(&ui);
                }
            }
        });
    }

    // Действия тулбара/сайдбара: срез печатает в stdout (VNC — заглушка).
    ui.on_action({
        let weak = ui.as_weak();
        let tabs = tabs.clone();
        move |id: SharedString| {
            let Some(ui) = weak.upgrade() else { return };
            match id.as_str() {
                "refresh-info" => {
                    let i = ui.get_active_index();
                    if let Some(t) = tabs.row_data(i.max(0) as usize) {
                        let ip = t.ip.to_string();
                        println!("refresh-info: {ip} (reconnect manually: close+add)");
                    }
                }
                "vnc" => {
                    // Тулбар: открыть отдельное окно/внешний клиент.
                    // С нижней кнопкой не пересекается: встроенный просмотр
                    // не трогаем; при живом встроенном сервер не
                    // перезапускается, внешний подключается к нему.
                    let ip = active_ip(&ui);
                    let has_window = APP.with(|c| c.borrow().as_ref().unwrap().vncw.contains_key(&ip));
                    if !has_window {
                        vnc_connect(&ui, &ip, true);
                    }
                }
                "vnc-connect" => {
                    // «Подключить»: встроенный просмотр; если внешний уже
                    // поднял сервер — встроенный подключится к нему без
                    // перезапуска, внешний остаётся жив.
                    let i = ui.get_active_index();
                    if let Some(t) = tabs.row_data(i.max(0) as usize) {
                        let ip = t.ip.to_string();
                        // Любая живая сессия тулбара (внешний клиент или
                        // отдельное окно) уже держит сервер на кассе —
                        // встроенный подключается без перезапуска.
                        let ext_live = APP.with(|c| c.borrow().as_ref().unwrap().vncw.contains_key(&ip));
                        vnc_connect_ext_aware(&ui, &ip, !ext_live);
                    }
                }
                "vnc-disconnect" => {
                    // Останавливает только встроенный просмотр.
                    let ip = active_ip(&ui);
                    stop_vnc(&ip);
                    ui.set_vnc_has_frame(false);
                    if let Some(model) = ui
                        .get_vnc_frames()
                        .as_any()
                        .downcast_ref::<slint::VecModel<slint::Image>>()
                    {
                        model.set_vec(vec![]);
                    }
                    ui.set_vnc_state("idle".into());
                    ui.set_vnc_message(SharedString::from(""));
                }
                other if other.starts_with("vnc-depth-") => {
                    let ip = active_ip(&ui);
                    if let Ok(code) = other["vnc-depth-".len()..].parse::<i32>() {
                        vnc_send(&ip, vnc::Cmd::SetDepth(vnc::depth_from_code(code)));
                    }
                }
                other => println!("action: {other}"),
            }
        }
    });

    ui.on_open_link(|v| println!("open link: {v}"));

    // Мышь VNC: маска уже посчитана в разметке; координаты виджета
    // масштабируем к фреймбуферу.
    {
        let weak = ui.as_weak();
        ui.on_vnc_pointer(move |x, y, mask| {
            let Some(ui) = weak.upgrade() else { return };
            // Координаты уже в пикселях фреймбуфера (масштаб в разметке).
            let ip = active_ip(&ui);
            vnc_send(&ip, vnc::Cmd::Pointer {
                x: x.max(0.0) as u16,
                y: y.max(0.0) as u16,
                mask: mask.clamp(0, 7) as u8,
            });
        });
    }

    // Клавиатура VNC.
    {
        let weak = ui.as_weak();
        ui.on_vnc_key(move |text: SharedString, down: bool| {
            let Some(ui) = weak.upgrade() else { return };
            let ip = active_ip(&ui);
            vnc_send(&ip, vnc::Cmd::Key { keysym: vnc::keysym_for(&text), down });
        });
    }

    // Ответ TOFU-диалога: канал гейта лежит в thread-local (кладёт его
    // handle_event при показе диалога).
    let weak_for_hk = ui.as_weak();
    ui.on_hostkey_answer(move |trust: bool| {
        // Диалог закрываем сразу: канал гейта получит ответ.
        if let Some(ui) = weak_for_hk.upgrade() {
            ui.set_hostkey_visible(false);
        }
        if let Some(tx) = HOSTKEY_REPLY.with(|cell| cell.borrow_mut().take()) {
            let _ = tx.send(trust);
        }
    });

    // Живой режим: без демо-данных спайка.
    ui.set_vnc_frames(ModelRc::new(slint::VecModel::<slint::Image>::default()));
    ui.set_vnc_state("idle".into());
    ui.set_status_event("Готово".into());
    ui.set_status_event_style("info".into());
    ui.set_problems(ModelRc::new(VecModel::from(vec![])));
    ui.set_collect_text("".into());
    // Демо-данные спайка в дефолтах main.slint — затираем при старте.
    clear_cards(&ui);

    ui.run()?;
    Ok(())
}

fn find_tab(tabs: &VecModel<CashTab>, ip: &str) -> Option<usize> {
    (0..tabs.row_count()).find(|&i| tabs.row_data(i).unwrap().ip.as_str() == ip)
}

fn save_sessions(tabs: &VecModel<CashTab>) {
    let ips: Vec<String> = (0..tabs.row_count())
        .filter_map(|i| tabs.row_data(i).map(|t| t.ip.to_string()))
        .collect();
    if let Err(e) = sessions::save(&ips) {
        eprintln!("sessions save: {e}");
    }
}

/// Запуск сессии вкладки + поток-читатель событий в UI.
fn connect_tab(ui: &CashControlWindow, tabs: &Rc<VecModel<CashTab>>, ip: &str) {
    let (cfg, passwords) = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        (a.cfg.clone(), a.passwords.clone())
    });
    if APP.with(|c| c.borrow().as_ref().unwrap().runtimes.contains_key(ip)) {
        return;
    }
    let (rt, rx) = session::spawn_tab(
        ip.to_string(),
        cfg.connection.clone(),
        passwords,
        None,
        paths::known_hosts_file(),
    );
    APP.with(|c| {
        c.borrow_mut()
            .as_mut()
            .unwrap()
            .runtimes
            .insert(ip.to_string(), rt)
    });

    let weak = ui.as_weak();
    let ip_owned = ip.to_string();
    // Поток-читатель: события сессии → event loop (данные — Send).
    std::thread::Builder::new()
        .name(format!("cc-app-events:{ip}"))
        .spawn(move || {
            for ev in rx {
                let weak = weak.clone();
                let ip = ip_owned.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    handle_event(&weak, &ip, ev);
                });
            }
        })
        .expect("spawn event reader");
}

fn handle_event(
    weak: &slint::Weak<CashControlWindow>,
    ip: &str,
    ev: session::TabEvent,
) {
    let Some(ui) = weak.upgrade() else { return };
    let tabs = APP.with(|c| c.borrow().as_ref().unwrap().tabs.clone());
    match ev {
        session::TabEvent::Status(s) => {
            let sl = match s {
                "online" => "ok",
                "connecting" => "slow",
                "error" => "timeout",
                _ => "", // offline — серая точка
            };
            if let Some(i) = find_tab(&tabs, ip) {
                if let Some(mut t) = tabs.row_data(i) {
                    t.status = sl.into();
                    tabs.set_row_data(i, t);
                }
            }
            if s == "offline" {
                // Сессия мертва: рантайм можно заводить заново выбором вкладки.
                APP.with(|c| c.borrow_mut().as_mut().unwrap().runtimes.remove(ip));
            }
        }
        session::TabEvent::Info(info) => {
            let c = Rc::new(TabCards {
                kassa: info.cards.first().map(|(_, r)| r.clone()).unwrap_or_default(),
                hardware: info.cards.get(1).map(|(_, r)| r.clone()).unwrap_or_default(),
                other: info.cards.get(2).map(|(_, r)| r.clone()).unwrap_or_default(),
                cash_type: info.cash_type,
            });
            let is_active = find_tab(&tabs, ip)
                .map(|i| i as i32 == ui.get_active_index())
                .unwrap_or(false);
            APP.with(|st| st.borrow_mut().as_mut().unwrap().cards.insert(ip.to_string(), c.clone()));
            if is_active {
                apply_cards(&ui, &c);
            }
        }
        session::TabEvent::HostKey { ref decision, ref fingerprint, .. } => {
        }
        session::TabEvent::HostKey { decision, fingerprint, reply, .. } => {
            // Канал ответа — в состояние окна; close-tab во время диалога
            // бросит send — гейт отвергнет подключение.
            store_hostkey_channel(reply);
            ui.set_hostkey_fingerprint(fingerprint.into());
            ui.set_hostkey_decision(
                if matches!(decision, cc_ssh::HostKeyDecision::Mismatch) {
                    "mismatch"
                } else {
                    "first-use"
                }
                .into(),
            );
            ui.set_hostkey_visible(true);
        }
    }
}


fn active_ip(ui: &CashControlWindow) -> String {
    APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        a.tabs
            .row_data(ui.get_active_index().max(0) as usize)
            .map(|t| t.ip.to_string())
            .unwrap_or_default()
    })
}

fn vnc_send(ip: &str, cmd: vnc::Cmd) {
    // Ввод может идти в сессию нижней кнопки (vncs) или тулбара (vncw).
    let has = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        a.vncs
            .get(ip)
            .or_else(|| a.vncw.get(ip))
            .map(|rt| rt.cmds.send(cmd).is_ok())
            .unwrap_or(false)
    });
    let _ = has;
}

fn vnc_connect(ui: &CashControlWindow, ip: &str, window_mode: bool) {
    vnc_connect_inner(ui, ip, window_mode, true)
}

/// Встроенный просмотр: start_server=false, если сервер на кассе уже
/// поднят другой нашей сессией (перезапуск killall оборвёт его клиента).
fn vnc_connect_ext_aware(ui: &CashControlWindow, ip: &str, start_server: bool) {
    vnc_connect_inner(ui, ip, false, start_server)
}

fn vnc_connect_inner(
    ui: &CashControlWindow,
    ip: &str,
    window_mode: bool,
    start_server: bool,
) {
    let (cfg, passwords, depth) = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        (
            a.cfg.clone(),
            a.passwords.clone(),
            ui.get_vnc_depth(),
        )
    });
    if !window_mode {
        // Очистка устаревшего кадра встроенного просмотра.
        ui.set_vnc_has_frame(false);
        if let Some(model) = ui
            .get_vnc_frames()
            .as_any()
            .downcast_ref::<slint::VecModel<slint::Image>>()
        {
            model.set_vec(vec![]);
        }
    }
    // Тулбар «VNC»: внешний vncviewer, если настроен/найден в soft/,
    // иначе отдельное окно кастомного VNC. «Подключить» внизу — всегда
    // встроенный просмотр. Паритет open_client из vnc_preview.py.
    let external = window_mode.then(vnc::resolve_vnc_client).flatten();
    // Если встроенный просмотр уже подключён — сервер на кассе не трогаем
    // (перезапуск x11vnc оборвёт его картинку), внешний клиент подключится
    // к тому же серверу (x11vnc -shared). Паритет _ensure_x11vnc.
    let embedded_alive = APP.with(|c| c.borrow().as_ref().unwrap().vncs.contains_key(ip));
    let (cmds, rx, stop) = match &external {
        Some(exe) => vnc::spawn_vnc_external(
            exe.clone(),
            ip.to_string(),
            cfg.connection.vnc_port,
            cfg.connection.clone(),
            passwords,
            !embedded_alive,
        ),
        None => vnc::spawn_vnc(
            ip.to_string(),
            cfg.connection.vnc_port,
            cfg.connection.clone(),
            passwords,
            depth,
            start_server && !embedded_alive,
        ),
    };
    let gen = APP.with(|c| {
        let mut a = c.borrow_mut();
        let a = a.as_mut().unwrap();
        let gen = a.vnc_gen;
        a.vnc_gen += 1;
        if window_mode {
            a.vncw.insert(ip.to_string(), VncRuntime { cmds, stop, external: external.is_some(), gen });
        } else {
            a.vncs.insert(ip.to_string(), VncRuntime { cmds, stop, external: false, gen });
        }
        gen
    });
    if window_mode {
        // Сессия тулбара (внешний клиент или отдельное окно): события читает
        // собственный насос — встроенный просмотр живёт по своему каналу и
        // с сессией тулбара не пересекается.
        if external.is_none() {
            open_vnc_window(ui, ip, depth);
        }
        let is_external = external.is_some();
        let weak_ev = ui.as_weak();
        let ip_ev = ip.to_string();
        std::thread::spawn(move || {
            while let Ok(ev) = rx.recv() {
                let weak_ev = weak_ev.clone();
                let ip_ev = ip_ev.clone();
                slint::invoke_from_event_loop(move || {
                    let Some(ui) = weak_ev.upgrade() else { return };
                    if is_external {
                        // Внешний клиент: в панель идут только статусы
                        // подключения (текст, не картинка).
                        match ev {
                            vnc::VncUiEvent::State(st, ref msg) if st == "connecting" => {
                                ui.set_vnc_state("connecting".into());
                                ui.set_vnc_message(msg.clone().into());
                            }
                            vnc::VncUiEvent::State(st, ref msg) if st == "error" => {
                                ui.set_vnc_state("error".into());
                                ui.set_vnc_message(msg.clone().into());
                            }
                            vnc::VncUiEvent::State(st, _) if st == "connected" => {
                                ui.set_vnc_state("idle".into());
                                ui.set_vnc_message(SharedString::from(""));
                            }
                            vnc::VncUiEvent::Closed => {
                                let mine = APP.with(|c| {
                                    let a = c.borrow();
                                    a.as_ref().unwrap().vncw.get(&ip_ev).map(|r| r.gen).unwrap_or(u64::MAX)
                                });
                                if mine == gen {
                                    APP.with(|c| c.borrow_mut().as_mut().unwrap().vncw.remove(&ip_ev));
                                }
                            }
                            _ => {}
                        }
                    } else {
                        // Отдельное окно кастомного VNC.
                        handle_vnc_event_window(&weak_ev, &ip_ev, ev);
                    }
                })
                .ok();
            }
        });
        return;
    }

    let weak = ui.as_weak();
    let ip_owned = ip.to_string();
    std::thread::Builder::new()
        .name(format!("cc-app-vnc-ev:{ip}"))
        .spawn(move || {
            for ev in rx {
                let weak = weak.clone();
                let ip = ip_owned.clone();
                let _ = slint::invoke_from_event_loop(move || handle_vnc_event(&weak, &ip, ev));
            }
        })
        .expect("spawn vnc event reader");
}

fn handle_vnc_event(
    weak: &slint::Weak<CashControlWindow>,
    ip: &str,
    ev: vnc::VncUiEvent,
) {
    let Some(ui) = weak.upgrade() else { return };
    // События чужой вкладки игнорируем в показе, но кадры активной — рисуем.
    let is_active = active_ip(&ui) == ip;
    // Роутинг в окно — только для сессий отдельного окна (external-сессия
    // окна не имеет: её события не должны гасить внешнего клиента).
    let in_window = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        a.vncw.get(ip).map(|r| !r.external).unwrap_or(false) && !a.vncs.contains_key(ip)
    });
    if in_window {
        handle_vnc_event_window(weak, ip, ev);
        return;
    }
    match ev {
        vnc::VncUiEvent::Connected { width, height } => {
            if is_active {
                ui.set_vnc_fb_w(width as f32);
                ui.set_vnc_fb_h(height as f32);
                ui.set_vnc_state("connected".into());
                ui.set_vnc_message(SharedString::from(""));
            }
        }
        vnc::VncUiEvent::Frame { w, h, rgba } => {
            if is_active {
                let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                    &rgba, w as u32, h as u32,
                );
                // Кадр — пересоздаваемый item: модель из одного элемента
                // (см. комментарий в VncView).
                if let Some(model) = ui
                    .get_vnc_frames()
                    .as_any()
                    .downcast_ref::<slint::VecModel<slint::Image>>()
                {
                    model.set_vec(vec![slint::Image::from_rgba8(buf)]);
                }
                // Property::set помечает dirty без сравнения — ставим только
                // при изменении, иначе каждый кадр рвёт фокус клавиатуры.
                if !ui.get_vnc_has_frame() {
                    ui.set_vnc_has_frame(true);
                }
                if ui.get_vnc_state() != "connected" {
                    ui.set_vnc_state("connected".into());
                }
            }
        }
        vnc::VncUiEvent::State(state, msg) => {
            if is_active {
                ui.set_vnc_state(state.into());
                ui.set_vnc_message(msg.into());
            }
        }
        vnc::VncUiEvent::Closed => {
            APP.with(|c| c.borrow_mut().as_mut().unwrap().vncs.remove(ip));
        }
    }
}

fn apply_cards(ui: &CashControlWindow, c: &TabCards) {
    ui.set_kassa_rows(ModelRc::new(VecModel::from(
        c.kassa.iter().map(info_row).collect::<Vec<_>>(),
    )));
    ui.set_hardware_rows(ModelRc::new(VecModel::from(
        c.hardware.iter().map(info_row).collect::<Vec<_>>(),
    )));
    ui.set_other_rows(ModelRc::new(VecModel::from(
        c.other.iter().map(info_row).collect::<Vec<_>>(),
    )));
    ui.set_info_loading(false);
}

/// Очистить карточки (закрыта вкладка / выбрана без данных).
fn clear_cards(ui: &CashControlWindow) {
    ui.set_kassa_rows(ModelRc::new(VecModel::from(vec![])));
    ui.set_hardware_rows(ModelRc::new(VecModel::from(vec![])));
    ui.set_other_rows(ModelRc::new(VecModel::from(vec![])));
    ui.set_info_loading(true);
    ui.set_status_event("".into());
}

/// Канал ответа TOFU-гейта: кладёт handle_event при показе диалога,
/// забирает колбэк hostkey-answer.
fn store_hostkey_channel(reply: mpsc::Sender<bool>) {
    HOSTKEY_REPLY.with(|cell| *cell.borrow_mut() = Some(reply));
}

thread_local! {
    static HOSTKEY_REPLY: RefCell<Option<mpsc::Sender<bool>>> = const { RefCell::new(None) };
}

/// Отдельное окно VNC: слот коалесинга + обработчики событий.
fn open_vnc_window(ui: &CashControlWindow, ip: &str, depth: i32) {
    let win = match VNC_WIN.with(|w| w.borrow().as_ref().and_then(|w| w.upgrade())) {
        Some(w) => w,
        None => {
            let Ok(w) = VncWindow::new() else { return };
            let ip2 = ip.to_string();
            w.on_key_event(move |t, d| vnc_send(&ip2, vnc::Cmd::Key { keysym: vnc::keysym_for(t.as_str()), down: d }));
            let ip2 = ip.to_string();
            w.on_pointer_act(move |x, y, m| {
                vnc_send(&ip2, vnc::Cmd::Pointer { x: x as u16, y: y as u16, mask: m as u8 })
            });
            let ip2 = ip.to_string();
            // Закрытие окна = остановка тулбар-сессии (паритет python).
            w.window().on_close_requested(move || {
                stop_window_vnc(&ip2);
                slint::CloseRequestResponse::HideWindow
            });
            w.set_frames(ModelRc::new(slint::VecModel::<slint::Image>::default()));
            w.set_depth(depth);
            w.set_state("connecting".into());
            w.show().ok();
            VNC_WIN.with(|v| *v.borrow_mut() = Some(w.as_weak()));
            w
        }
    };
    win.set_ip(ip.into());
    win.set_state("connecting".into());
}

fn handle_vnc_event_window(
    weak: &slint::Weak<CashControlWindow>,
    ip: &str,
    ev: vnc::VncUiEvent,
) {
    let Some(win) = VNC_WIN.with(|w| w.borrow().as_ref().and_then(|w| w.upgrade())) else {
        // Окно закрыто — тулбар-сессия больше не нужна.
        stop_window_vnc(ip);
        return;
    };
    match ev {
        vnc::VncUiEvent::Connected { width, height } => {
            win.set_fb_w(width as f32);
            win.set_fb_h(height as f32);
            win.set_state("connected".into());
            win.set_message(SharedString::from(""));
        }
        vnc::VncUiEvent::Frame { w, h, rgba } => {
            let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                &rgba, w as u32, h as u32,
            );
            if let Some(model) = win
                .get_frames()
                .as_any()
                .downcast_ref::<slint::VecModel<slint::Image>>()
            {
                model.set_vec(vec![slint::Image::from_rgba8(buf)]);
            }
            if !win.get_has_frame() {
                win.set_has_frame(true);
            }
        }
        vnc::VncUiEvent::State(state, msg) => {
            win.set_state(state.into());
            win.set_message(msg.into());
        }
        vnc::VncUiEvent::Closed => {
            win.set_state("closed".into());
            win.set_has_frame(false);
            APP.with(|c| c.borrow_mut().as_mut().unwrap().vncw.remove(ip));
        }
    }
}

fn stop_vnc(ip: &str) {
    if let Some(rt) = APP.with(|c| c.borrow_mut().as_mut().unwrap().vncs.remove(ip)) {
        let _ = rt.stop.send(());
    }
}

/// Остановка тулбар-сессии (vncw) и закрытие отдельного окна.
/// Встроенный просмотр не трогает.
fn stop_window_vnc(ip: &str) {
    if let Some(rt) = APP.with(|c| c.borrow_mut().as_mut().unwrap().vncw.remove(ip)) {
        let _ = rt.stop.send(());
    }
    if let Some(win) = VNC_WIN.with(|w| w.borrow().as_ref().and_then(|w| w.upgrade())) {
        win.hide().ok();
    }
    VNC_WIN.with(|w| *w.borrow_mut() = None);
}

fn vnc_show_none(ui: &CashControlWindow) {
    ui.set_vnc_has_frame(false);
    if let Some(model) = ui
        .get_vnc_frames()
        .as_any()
        .downcast_ref::<slint::VecModel<slint::Image>>()
    {
        model.set_vec(vec![]);
    }
    if let Some(win) = VNC_WIN.with(|w| w.borrow().as_ref().and_then(|w| w.upgrade())) {
        win.hide().ok();
    }
    VNC_WIN.with(|w| *w.borrow_mut() = None);
}
