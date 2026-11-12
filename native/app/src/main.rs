// Не показывать консоль в release-сборке под Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod collect;
mod config;
mod hostkeys;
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
    notifications: Rc<VecModel<HistoryEntry>>,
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
    /// Успешный пароль последнего подключения вкладки (в памяти).
    auth_passwords: HashMap<String, String>,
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

    let notifications: Rc<VecModel<HistoryEntry>> = Rc::new(VecModel::from(vec![]));
    ui.set_notifications(ModelRc::from(notifications.clone()));

    // Карточки и рантаймы вкладок — по IP.
    APP.with(|c| {
        *c.borrow_mut() = Some(AppState {
            tabs: tabs.clone(),
            notifications: notifications.clone(),
            runtimes: HashMap::new(),
            cards: HashMap::new(),
            vncs: HashMap::new(),
            vncw: HashMap::new(),
            vnc_gen: 0,
            cfg: cfg.clone(),
            passwords: passwords.clone(),
            auth_passwords: HashMap::new(),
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
                "restart" => {
                    let ip = active_ip(&ui);
                    notify(&ui, "…", &format!("{ip}: перезагрузка ПО…"));
                    exec_remote(&ui, &ip, "cash restart", 60, false, "Перезагрузка ПО выполнена");
                }
                "reboot" => {
                    ui.set_reboot_ip(active_ip(&ui).into());
                    ui.set_reboot_open(true);
                }
                "ssh" => {
                    let ip = active_ip(&ui);
                    launch_kitty(&ui, &ip);
                }
                "winscp" => {
                    let ip = active_ip(&ui);
                    launch_winscp(&ui, &ip);
                }
                "db" => {
                    let ip = active_ip(&ui);
                    launch_db(&ui, &ip);
                }
                "logs" => notify(&ui, "!", "Скачивание логов — в разработке"),
                "keyboard" => notify(&ui, "!", "Экранная клавиатура — в разработке"),
                other => println!("action: {other}"),
            }
        }
    });

    // Подтверждение ребута: команда рвёт соединение — это ожидаемо.
    ui.on_reboot_confirm({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let ip = ui.get_reboot_ip().to_string();
            notify(&ui, "…", &format!("{ip}: перезагрузка кассы…"));
            exec_remote(&ui, &ip, "cash reboot", 10, true, "Команда перезагрузки отправлена");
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
        session::TabEvent::Authed(pw) => {
            APP.with(|c| {
                c.borrow_mut()
                    .as_mut()
                    .unwrap()
                    .auth_passwords
                    .insert(ip.to_string(), pw);
            });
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

/// Уведомление в нижнюю панель (новые сверху). Паритет feedback.notify.
fn notify(ui: &CashControlWindow, icon: &str, msg: &str) {
    let time = chrono::Local::now().format("%H:%M:%S").to_string();
    let model = ui.get_notifications();
    if let Some(vm) = model.as_any().downcast_ref::<VecModel<HistoryEntry>>() {
        vm.insert(0, HistoryEntry {
            icon: icon.into(),
            time: time.into(),
            message: msg.into(),
        });
    }
}

/// Одноразовое SSH-действие (restart/reboot): свой поток+рантайм,
/// пароли и параметры подключения из настроек. Результат — notify.
fn exec_remote(ui: &CashControlWindow, ip: &str, cmd: &str, timeout: u64, ignore_dc: bool, ok_msg: &str) {
    let (cfg, passwords) = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        (a.cfg.connection.clone(), a.passwords.clone())
    });
    let weak = ui.as_weak();
    let ip = ip.to_string();
    let cmd = cmd.to_string();
    let ok_msg = ok_msg.to_string();
    std::thread::Builder::new()
        .name(format!("cc-app-exec:{ip}"))
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(async move {
                let (events, _rx) = cc_ssh::EventBus::new(1);
                let ssh = cc_ssh::SshSession::new(
                    ip.clone(),
                    cfg.ssh_port,
                    cfg.ssh_login.clone(),
                    passwords,
                    paths::known_hosts_file(),
                    std::sync::Arc::new(cc_ssh::session::AutoTrustGate),
                    events,
                    std::time::Duration::from_secs_f64(cfg.connect_timeout.max(1.0)),
                    std::time::Duration::from_secs(timeout.max(1)),
                    2,
                    Some(std::time::Duration::from_secs(15)),
                    3,
                    std::time::Duration::from_millis(300),
                );
                if let Err(e) = ssh.connect().await {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            notify(&ui, "!", &format!("{ip}: SSH: {e}"));
                        }
                    });
                    return;
                }
                let res = ssh.exec(&cmd, Some(std::time::Duration::from_secs(timeout.max(1)))).await;
                let msg = match res {
                    Ok(r) if r.exit_code == 0 => ok_msg.clone(),
                    Ok(r) => format!(
                        "{ip}: ошибка (exit {}): {}",
                        r.exit_code,
                        String::from_utf8_lossy(&r.stderr).trim().chars().take(160).collect::<String>()
                    ),
                    Err(_e) if ignore_dc => {
                        // Обрыв после команды — ожидаемо для reboot.
                        ok_msg.clone()
                    }
                    Err(e) => format!("{ip}: SSH: {e}"),
                };
                let icon = if msg == ok_msg { "+" } else { "!" };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        notify(&ui, icon, &msg);
                    }
                });
            });
        })
        .expect("spawn exec thread");
}

fn spawn_detached(cmd: &mut std::process::Command) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW 0x08000000: паритет python creationflags.
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn().is_ok()
}

fn auth_password_for(ip: &str) -> Option<String> {
    APP.with(|c| c.borrow().as_ref().unwrap().auth_passwords.get(ip).cloned())
}

/// KiTTY: kitty.exe login@ip -P port [-pw пароль]. Пароль — успешный
/// пароль вкладки; без него клиент спросит сам. Синхронизацию hostkeys
/// KiTTY (реестр) не переносим — KiTTY спросит ключ сама.
fn launch_kitty(ui: &CashControlWindow, ip: &str) {
    let cfg_path = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        a.cfg.programs.ssh_client_path.clone()
    });
    let exe = cfg_path
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| {
            let p = paths::soft_dir().join("kitty.exe");
            p.is_file().then_some(p)
        });
    let Some(exe) = exe else {
        notify(ui, "!", "KiTTY не найдена: soft/kitty.exe или Настройки → Программы");
        return;
    };
    let login_at_host = format!(
        "{}@{}",
        APP.with(|c| c.borrow().as_ref().unwrap().cfg.connection.ssh_login.clone()),
        ip
    );
    let port = APP.with(|c| c.borrow().as_ref().unwrap().cfg.connection.ssh_port.to_string());
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg(&login_at_host).arg("-P").arg(&port);
    if let Some(pw) = auth_password_for(ip) {
        cmd.arg("-pw").arg(pw);
    }
    if spawn_detached(&mut cmd) {
        notify(ui, "+", &format!("SSH: {ip}"));
    } else {
        notify(ui, "!", &format!("SSH: не удалось запустить {}", exe.display()));
    }
}

/// WinSCP: URI scp:// (tinycore) либо sftp:// (ubuntu), пароль через
/// временный файл (UTF-8 BOM, удаление через 30 с), hostkey — fingerprints
/// из known_hosts; без них — предупреждение (WinSCP спросит сам).
fn launch_winscp(ui: &CashControlWindow, ip: &str) {
    let (cfg_path, ssh_port, ssh_login) = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        (
            a.cfg.programs.winscp_path.clone(),
            a.cfg.connection.ssh_port,
            a.cfg.connection.ssh_login.clone(),
        )
    });
    let exe = cfg_path
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| {
            let p = paths::soft_dir().join("WinSCP.exe");
            p.is_file().then_some(p)
        });
    let Some(exe) = exe else {
        notify(ui, "!", "WinSCP не найден: soft/WinSCP.exe или Настройки → Программы");
        return;
    };
    let Some(password) = auth_password_for(ip) else {
        notify(ui, "!", &format!("{ip}: нет пароля — сначала подключитесь к кассе"));
        return;
    };
    // TODO: os_type из инвентаризации (ubuntu → sftp); сейчас scp (tinycore).
    let uri = format!("scp://{ip}:{ssh_port}/");

    // Временный файл пароля (write_pwfile: utf-8-sig).
    let name = std::env::temp_dir().join(format!(
        "cashctl-pw-{}.txt",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64 + d.as_secs())
            .unwrap_or(0)
    ));
    if std::fs::write(&name, format!("\u{feff}{password}")).is_err() {
        notify(ui, "!", "WinSCP: не удалось создать файл пароля");
        return;
    }
    let pwfile = name.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(30));
        let _ = std::fs::remove_file(pwfile);
    });

    // hostkey: fingerprint хоста из known_hosts (формат WinSCP).
    let host_expr = if ssh_port == 22 {
        ip.to_string()
    } else {
        format!("[{ip}]:{ssh_port}")
    };
    let fps = hostkeys::read_host_fingerprints(&paths::known_hosts_file(), &host_expr);
    if fps.is_empty() {
        notify(ui, "!", &format!("{ip}: ключ не в known_hosts — WinSCP спросит подтверждение"));
    }

    let mut cmd = std::process::Command::new(&exe);
    cmd.arg(&uri)
        .arg(format!("/username={ssh_login}"))
        .arg(format!("/password={}", name.display()))
        .arg("/passwordsfromfiles");
    if !fps.is_empty() {
        cmd.arg(format!("/hostkey={}", fps.join(";")));
    }
    cmd.arg("/rawsettings").arg("AuthKI=0").arg("AuthTIS=0").arg("AuthGSSAPI=0");
    if spawn_detached(&mut cmd) {
        notify(ui, "+", &format!("WinSCP: {ip}"));
    } else {
        notify(ui, "!", &format!("WinSCP: не удалось запустить {}", exe.display()));
        let _ = std::fs::remove_file(name);
    }
}

/// Внешний pg-клиент по шаблону db_args_template; без пути — заглушка
/// встроенного DB Viewer (отдельный срез).
fn launch_db(ui: &CashControlWindow, ip: &str) {
    let (cfg, conn) = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        (a.cfg.programs.clone(), a.cfg.connection.clone())
    });
    let Some(p) = cfg.db_client_path.filter(|p| !p.trim().is_empty()) else {
        notify(ui, "!", "Встроенный DB Viewer — в разработке (срез 15+)");
        return;
    };
    if !std::path::Path::new(&p).is_file() {
        notify(ui, "!", &format!("PostgreSQL клиент: файл не найден: {p}"));
        return;
    }
    let vars = [
        ("{host}", ip.to_string()),
        ("{port}", conn.ssh_port.to_string()),
        ("{login}", conn.ssh_login.clone()),
        ("{db_port}", conn.db_port.to_string()),
        ("{db_login}", conn.db_login.clone()),
        ("{display}", "0".to_string()),
    ];
    let mut args = cfg.db_args_template;
    for (k, v) in vars {
        args = args.replace(k, &v);
    }
    let mut cmd = std::process::Command::new(&p);
    cmd.args(args.split_whitespace());
    if spawn_detached(&mut cmd) {
        notify(ui, "+", &format!("PostgreSQL клиент: {ip}"));
    } else {
        notify(ui, "!", &format!("PostgreSQL клиент: не удалось запустить {p}"));
    }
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
