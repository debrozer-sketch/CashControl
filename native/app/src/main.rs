// Не показывать консоль в release-сборке под Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod collect;
mod commands;
mod config;
mod hostkeys;
mod help;
mod keystore;
mod keyboard;
mod logging;
mod logs_collect;
mod paths;
mod psql;
mod registry;
mod session;
mod sessions;
mod vnc;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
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
    /// Тип ОС кассы (tinycore/ubuntu): сценарии scp/sftp и подписи.
    os_type: Option<String>,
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

/// Снимок показа встроенного VNC одной вкладки (переключение вкладок
/// не теряет кадр и состояние; паритет: «каждая вкладка — своя сущность»).
#[derive(Clone, Default)]
struct VncUiSnapshot {
    frame: Option<slint::Image>,
    state: SharedString,
    message: SharedString,
    fb_w: f32,
    fb_h: f32,
    has_frame: bool,
}

impl VncUiSnapshot {
    fn apply(&self, ui: &CashControlWindow) {
        let model = ui.get_vnc_frames();
        if let Some(vm) = model.as_any().downcast_ref::<slint::VecModel<slint::Image>>() {
            match &self.frame {
                Some(img) => vm.set_vec(vec![img.clone()]),
                None => vm.set_vec(vec![]),
            }
        }
        if ui.get_vnc_has_frame() != self.has_frame {
            ui.set_vnc_has_frame(self.has_frame);
        }
        if ui.get_vnc_state() != self.state {
            ui.set_vnc_state(self.state.clone());
        }
        if ui.get_vnc_message() != self.message {
            ui.set_vnc_message(self.message.clone());
        }
        if ui.get_vnc_fb_w() != self.fb_w {
            ui.set_vnc_fb_w(self.fb_w);
        }
        if ui.get_vnc_fb_h() != self.fb_h {
            ui.set_vnc_fb_h(self.fb_h);
        }
    }
}

struct AppState {
    tabs: Rc<VecModel<CashTab>>,
    runtimes: HashMap<String, session::TabSession>,
    cards: HashMap<String, Rc<TabCards>>,
    /// Встроенный просмотр (кнопка «Подключить» внизу).
    vncs: HashMap<String, VncRuntime>,
    /// Отдельное окно/внешний клиент (кнопка «VNC» в тулбаре).
    vncw: HashMap<String, VncRuntime>,
    /// Снимок UI встроенного VNC на вкладку: кадр, состояние, размеры.
    vnc_ui: HashMap<String, VncUiSnapshot>,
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
    // Один хук паник: файл cc-app-panic.log (диагностика без консоли) +
    // общий лог приложения.
    std::panic::set_hook(Box::new(|info| {
        let bt = std::backtrace::Backtrace::force_capture();
        let msg = format!("PANIC: {info}\nbacktrace:\n{:?}\n", bt);
        eprintln!("{msg}");
        crate::vnc::dbg_log(&format!("PANIC: {info}"));
        logging::log(logging::Level::Error, "panic", &format!("{info}"));
        logging::log(logging::Level::Debug, "panic", &format!("backtrace:\n{bt:?}"));
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true)
            .open(paths::data_dir().join("cc-app-panic.log"))
        {
            use std::io::Write;
            let _ = f.write_all(msg.as_bytes());
        }
    }));
    logging::init();

    let ui = CashControlWindow::new()?;

    let cfg = config::load();
    logging::info(
        "app",
        &format!("start: app_root={}", paths::app_root().display()),
    );
    let master_key = keystore::load_master_key().ok();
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
            runtimes: HashMap::new(),
            cards: HashMap::new(),
            vncs: HashMap::new(),
            vncw: HashMap::new(),
            vnc_ui: HashMap::new(),
            vnc_gen: 0,
            cfg: cfg.clone(),
            passwords: passwords.clone(),
            auth_passwords: HashMap::new(),
        });
    });

    // Мастер первого запуска (паритет is_first_launch): окно мастера
    // открывается из event loop (show до loop — пустое окно без ввода),
    // главное окно на время мастера скрывается. ui.run() — один, в конце.
    if !cfg.general.setup_completed {
        let weak = ui.as_weak();
        slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                // Сначала мастер, потом скрытие главного: иначе run()
                // видит ноль окон и завершает приложение.
                open_wizard(&ui);
                ui.hide().ok();
            }
        })
        .ok();
    }
    ui.window().on_close_requested(|| {
        slint::quit_event_loop().ok();
        slint::CloseRequestResponse::HideWindow
    });

    // Восстановление вкладок (без автоконнекта: подключение по выбору).
    for ip in sessions::load() {
        tabs.push(tab(&ip, ""));
    }
    if tabs.row_count() > 0 {
        ui.set_active_index(tabs.row_count() as i32 - 1);
        let last_ip = tabs.row_data(tabs.row_count() - 1).unwrap().ip.to_string();
        connect_tab(&ui, &last_ip);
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
            connect_tab(&weak.upgrade().unwrap(), &ip);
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
                connect_tab(&weak.upgrade().unwrap(), &ip);
                return;
            }
            let Some(ui) = weak.upgrade() else { return };
            if let Some(c) = APP.with(|c| c.borrow().as_ref().unwrap().cards.get(&ip).cloned()) {
                apply_cards(&ui, &c);
            } else {
                clear_cards(&ui);
            }
            // VNC-панель следует за вкладкой: показываем её снимок
            // (кадр и состояние), при отсутствии — idle.
            let sn = APP.with(|c| c.borrow().as_ref().unwrap().vnc_ui.get(&ip).cloned());
            match sn {
                Some(sn) => sn.apply(&ui),
                None => {
                    vnc_show_none(&ui);
                    ui.set_vnc_state("idle".into());
                    ui.set_vnc_message("".into());
                }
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
                connect_tab(&ui2, &ip2);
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
                    APP.with(|c| {
                        c.borrow_mut().as_mut().unwrap().vnc_ui.remove(&ip);
                    });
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
                "term" => {
                    let ip = active_ip(&ui);
                    if ip.is_empty() {
                        notify(&ui, "!", "Терминал: нет активной вкладки с IP");
                    } else {
                        open_terminal(&ui, &ip);
                    }
                }
                other if other.starts_with("fix:") => {
                    // Порт DNSFix: запись целевых значений в catalog одной
                    // транзакцией; фактический resolv.conf перепишет udev
                    // при перезагрузке кассы.
                    let what = &other["fix:".len()..];
                    if what == "DNS" {
                        let ip = active_ip(&ui);
                        match crate::psql::build_write_batch_command(&[
                            ("DNS1", crate::collect::DNS_TARGETS[0].1),
                            ("DNS2", crate::collect::DNS_TARGETS[1].1),
                        ]) {
                            Ok(cmd) => {
                                notify(&ui, "…", &format!("{ip}: исправление DNS…"));
                                exec_remote(&ui, &ip, &cmd, 30, false, "DNS в базе приведён к целевым значениям (77.88.8.8, 192.168.0.254)");
                            }
                            Err(e) => notify(&ui, "!", &format!("Команда исправления не собрана: {e}")),
                        }
                    } else {
                        println!("fix: {what} — не реализовано");
                    }
                }
                "winscp" => {
                    let ip = active_ip(&ui);
                    launch_winscp(&ui, &ip);
                }
                "db" => {
                    let ip = active_ip(&ui);
                    launch_db(&ui, &ip);
                }
                "settings" => open_settings(&ui),
                "command-editor" => open_command_editor(&ui),
                "journal" => ui.set_status_expanded(true),
                "about" => open_help(Some(help::PAGES.len() - 1)),
                "logs" => {
                    let ip = active_ip(&ui);
                    if ip.is_empty() {
                        notify(&ui, "!", "Логи: нет активной вкладки с IP");
                    } else {
                        collect_kassa_logs(&ui, &ip);
                    }
                }
                "keyboard" => open_keyboard_window(&ui),
                "commands" => open_commands_menu(&ui),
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
            notify(&ui, ":", &format!("{ip}: перезагрузка кассы:"));
            exec_remote(&ui, &ip, "cash reboot", 10, true, "Команда перезагрузки отправлена");
        }
    });

    // Команды: выполнение выбранного пункта меню + конструктор.
    ui.on_command_run({
        let weak = ui.as_weak();
        move |idx| {
            if let Some(ui) = weak.upgrade() {
                run_command(&ui, idx);
            }
        }
    });
    ui.on_commands_editor({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                open_command_editor(&ui);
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
fn connect_tab(ui: &CashControlWindow, ip: &str) {
    let (cfg, passwords) = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        (a.cfg.clone(), a.passwords.clone())
    });
    if APP.with(|c| c.borrow().as_ref().unwrap().runtimes.contains_key(ip)) {
        return;
    }
    logging::info("session", &format!("connect: {ip}"));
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
            if s == "error" {
                logging::warn("session", &format!("{ip}: status error"));
            } else if s == "offline" {
                logging::info("session", &format!("{ip}: offline"));
            }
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
                os_type: info.os_type,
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
    // Журналируем уведомления: "!" — ошибка, остальное — информация.
    if icon == "!" {
        logging::error("notify", msg);
    } else {
        logging::info("notify", msg);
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

/// Прогресс сбора логов в полосу под тулбаром (v3: status.show_progress).
fn collect_progress(weak: slint::Weak<CashControlWindow>, text: String, frac: f32) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_collect_text(text.into());
            ui.set_collect_progress(frac.clamp(0.0, 1.0));
        }
    });
}

/// Сбор логов с кассы (паритет collect_logs v3): упаковка tar на кассе,
/// скачивание по SCP в data/collected, удаление удалённых временных
/// файлов, отчёт уведомлением и открытие папки.
fn collect_kassa_logs(ui: &CashControlWindow, ip: &str) {
    let (cfg, passwords) = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        (a.cfg.connection.clone(), a.passwords.clone())
    });
    let ip = ip.to_string();
    logging::info("logs", &format!("сбор логов: {ip}"));
    notify(ui, "…", &format!("{ip}: сбор логов — определение размеров…"));

    let weak = ui.as_weak();
    let ip2 = ip.clone();
    std::thread::Builder::new()
        .name(format!("cc-logs:{ip}"))
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(async move {
                let (events, mut rx) = cc_ssh::EventBus::new(4);
                let ssh = cc_ssh::SshSession::new(
                    ip2.clone(),
                    cfg.ssh_port,
                    cfg.ssh_login.clone(),
                    passwords,
                    paths::known_hosts_file(),
                    std::sync::Arc::new(cc_ssh::session::AutoTrustGate),
                    events,
                    std::time::Duration::from_secs_f64(cfg.connect_timeout.max(1.0)),
                    std::time::Duration::from_secs(600),
                    2,
                    Some(std::time::Duration::from_secs(15)),
                    3,
                    std::time::Duration::from_millis(300),
                );
                let finish = |weak: slint::Weak<CashControlWindow>, icon: &str, msg: String| {
                    let icon = icon.to_string();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            notify(&ui, &icon, &msg);
                            ui.set_collect_text("".into());
                            ui.set_status_event(msg.into());
                            let style = if icon == "!" { "error" } else { "ok" };
                            ui.set_status_event_style(style.into());
                        }
                    });
                };
                if let Err(e) = ssh.connect().await {
                    finish(weak.clone(), "!", format!("{ip}: сбор логов — SSH: {e}"));
                    return;
                }
                // 1. Размеры каталогов (до упаковки).
                let mut size_report = String::new();
                let t = std::time::Duration::from_secs(60);
                collect_progress(weak.clone(),  format!("{ip}: определение размеров каталогов"), 0.0);
                if let Ok(r) = ssh.exec(&logs_collect::build_size_command(), Some(t)).await {
                    if r.exit_code == 0 {
                        let rep = logs_collect::REMOTE_SIZE_REPORT;
                        if let Ok(r) = ssh.exec(&format!("cat '{rep}'"), Some(t)).await {
                            size_report = String::from_utf8_lossy(&r.stdout).trim().to_string();
                        }
                    }
                }
                // 2. Подсчёт файлов.
                collect_progress(weak.clone(),  format!("{ip}: подсчёт файлов"), 0.0);
                let t = std::time::Duration::from_secs(120);
                let total = ssh
                    .exec(&logs_collect::count_files_command(), Some(t))
                    .await
                    .ok()
                    .and_then(|r| String::from_utf8_lossy(&r.stdout).trim().parse::<u64>().ok())
                    .unwrap_or(0);
                // 3. Упаковка: tar -czvf, строка на объект — как в v3,
                // проценты по числу строк против подсчёта.
                let t = std::time::Duration::from_secs(600);
                let tar_id = ssh.execute_streaming(&logs_collect::build_tar_command(true), Some(t));
                let (done_tx, done_rx) = tokio::sync::oneshot::channel::<(i32, String)>();
                {
                    let weak = weak.clone();
                    let label = format!(
                        "{ip}: упаковка{}",
                        if total > 0 { format!(" ({total} файлов)") } else { String::new() }
                    );
                    tokio::spawn(async move {
                        let mut packed: u64 = 0;
                        let mut last_pct: i64 = -1;
                        while let Some(ev) = rx.recv().await {
                            match ev {
                                cc_ssh::SshEvent::StreamLine { id, line: _ } if id == tar_id => {
                                    packed += 1;
                                    if total > 0 {
                                        let pct = (packed as f32 / total as f32 * 100.0) as i64;
                                        if pct != last_pct {
                                            last_pct = pct;
                                            collect_progress(
                                                weak.clone(),
                                                format!("{label}: {packed}/{total}"),
                                                packed as f32 / total as f32,
                                            );
                                        }
                                    } else if packed.is_multiple_of(25) {
                                        collect_progress(weak.clone(), format!("{label}: {packed}"), 0.0);
                                    }
                                }
                                cc_ssh::SshEvent::StreamEnd { id, exit_code, stderr } if id == tar_id => {
                                    let _ = done_tx.send((exit_code, stderr));
                                    break;
                                }
                                _ => {}
                            }
                        }
                    });
                }
                let (tar_code, tar_err) = done_rx.await.unwrap_or((-1, String::new()));
                if tar_code != 0 {
                    let err = if tar_err.trim().is_empty() { format!("код {tar_code}") } else { tar_err };
                    finish(weak.clone(), "!", format!("{ip}: сбор логов — tar: {}", err.trim()));
                    return;
                }
                // 4. Размер архива, потолок.
                let t = std::time::Duration::from_secs(30);
                let arc = logs_collect::REMOTE_ARCHIVE;
                let rep = logs_collect::REMOTE_SIZE_REPORT;
                let bytes = match ssh.exec(&format!("wc -c < '{arc}'"), Some(t)).await {
                    Ok(r) => String::from_utf8_lossy(&r.stdout)
                        .trim()
                        .parse::<u64>()
                        .unwrap_or(0),
                    Err(e) => {
                        finish(weak.clone(),  "!", format!("{ip}: сбор логов — размер: {e}"));
                        return;
                    }
                };
                if bytes > logs_collect::MAX_ARCHIVE_BYTES {
                    let _ = ssh.exec(&format!("rm -f '{arc}'"), Some(t)).await;
                    finish(
                        weak.clone(),
                        "!",
                        format!(
                            "{ip}: архив {} — больше потолка 512 МБ, качать не буду",
                            logs_collect::human_size(bytes as f64)
                        ),
                    );
                    return;
                }
                // 5. Скачивание: прогресс по росту локального .part.
                let dl_label = format!(
                    "{ip}: скачивание {}",
                    logs_collect::human_size(bytes as f64)
                );
                collect_progress(weak.clone(),  format!("{dl_label}: 0%"), 0.0);
                let dir = logs_collect::dest_dir();
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    finish(weak.clone(), "!", format!("{ip}: сбор логов — {e}"));
                    return;
                }
                let local = dir.join(format!("{}.part", logs_collect::archive_name(&ip2)));
                let target = local.with_file_name(
                    local
                        .file_name()
                        .map(|n| n.to_string_lossy().trim_end_matches(".part").to_string())
                        .unwrap_or_default(),
                );
                let poller = {
                    let weak = weak.clone();
                    let local = local.clone();
                    let label = dl_label.clone();
                    tokio::spawn(async move {
                        let mut tick = tokio::time::interval(std::time::Duration::from_millis(300));
                        loop {
                            tick.tick().await;
                            let size = std::fs::metadata(&local).map(|m| m.len()).unwrap_or(0);
                            if bytes > 0 {
                                let frac = (size as f32 / bytes as f32).clamp(0.0, 1.0);
                                collect_progress(
                                    weak.clone(),
                                    format!("{label}: {}%", (frac * 100.0) as u64),
                                    frac,
                                );
                            }
                        }
                    })
                };
                if let Err(e) = ssh.scp_download(logs_collect::REMOTE_ARCHIVE, &local, false).await {
                    poller.abort();
                    let _ = std::fs::remove_file(&local);
                    finish(weak.clone(), "!", format!("{ip}: сбор логов — скачивание: {e}"));
                    return;
                }
                poller.abort();
                if let Err(e) = std::fs::rename(&local, &target) {
                    finish(weak.clone(),  "!", format!("{ip}: сбор логов — {e}"));
                    return;
                }
                let t = std::time::Duration::from_secs(30);
                let _ = ssh
                    .exec(&format!("rm -f '{arc}' '{rep}'"), Some(t))
                    .await;
                logging::audit("ui", "collect_logs", &ip2, "success", &target.display().to_string());
                let mut parts = vec![format!(
                    "{} — {}",
                    target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    logs_collect::human_size(bytes as f64)
                )];
                if total > 0 {
                    parts.push(format!("файлов: {total}"));
                }
                if let Some((size, path)) = logs_collect::largest_source(&size_report) {
                    parts.push(format!("наибольший: {size} {path}"));
                }
                let folder = dir.clone();
                finish(weak.clone(), "+", format!("{ip}: сбор логов завершён, {}", parts.join(", ")));
                collect_progress(weak.clone(),  String::new(), 0.0);
                let _ = std::process::Command::new("explorer").arg(folder.as_os_str()).spawn();
            });
        })
        .expect("spawn logs thread");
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
    // Встроенный терминал: основной путь кнопки SSH (окно cc-termui).
    if ip.is_empty() {
        notify(ui, "!", "SSH: нет активной вкладки с IP");
        return;
    }
    open_terminal(ui, ip);
    // KiTTY — только по явно заданному пути (Настройки → Программы);
    // без пути и без комплекта запускаем встроенный терминал.
    let cfg_path = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        a.cfg.programs.ssh_client_path.clone()
    });
    let Some(path) = cfg_path.filter(|p| !p.trim().is_empty()) else {
        return;
    };
    let exe = std::path::PathBuf::from(&path);
    if !exe.is_file() {
        notify(ui, "!", &format!("KiTTY: файл не найден ({path})"));
        return;
    }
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
    let exe = cfg_path.map(std::path::PathBuf::from).filter(|p| p.is_file());
    let Some(exe) = exe else {
        // Только явно настроенный путь: soft/ больше не подставляется молча —
        // иначе удаление пути в настройках ничего не меняло. Не настроен —
        // открываем встроенный файловый менеджер.
        notify(
            ui,
            "i",
            "WinSCP не настроен (Настройки → Программы) — открыт встроенный менеджер файлов",
        );
        open_file_manager(ui, ip);
        return;
    };
    let Some(password) = auth_password_for(ip) else {
        notify(ui, "!", &format!("{ip}: нет пароля — сначала подключитесь к кассе"));
        return;
    };
    // Схема по типу ОС кассы (инвентаризация): ubuntu — sftp, иначе scp.
    let os_type = APP.with(|c| {
        c.borrow()
            .as_ref()
            .unwrap()
            .cards
            .get(ip)
            .and_then(|c| c.os_type.clone())
            .unwrap_or_default()
    });
    let scheme = if os_type.to_lowercase().contains("ubuntu") {
        "sftp"
    } else {
        "scp"
    };
    let uri = format!("{scheme}://{ip}:{ssh_port}/");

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
        open_db_viewer(ui, ip);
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

// ── Настройки ────────────────────────────────────────────────────────────

fn open_settings(ui: &CashControlWindow) {
    let cfg = APP.with(|c| c.borrow().as_ref().unwrap().cfg.clone());
    let master_key = keystore::load_master_key().ok();
    let ssh_pwds = master_key
        .as_ref()
        .map(|k| keystore::decrypt_passwords(&cfg.connection.ssh_passwords_encrypted, k))
        .unwrap_or_default();
    let db_pwds = master_key
        .as_ref()
        .map(|k| keystore::decrypt_passwords(&cfg.connection.db_passwords_encrypted, k))
        .unwrap_or_default();

    let win = SettingsWindow::new().expect("settings window");
    win.set_ssh_login(cfg.connection.ssh_login.clone().into());
    win.set_ssh_port(cfg.connection.ssh_port.to_string().into());
    win.set_confirm_key(cfg.connection.ssh_confirm_first_key);
    win.set_db_login(cfg.connection.db_login.clone().into());
    win.set_db_port(cfg.connection.db_port.to_string().into());
    win.set_timeout(cfg.connection.timeout.to_string().into());
    win.set_ssh_pwds(ssh_pwds.join("\n").into());
    win.set_db_pwds(db_pwds.join("\n").into());
    win.set_ssh_path(cfg.programs.ssh_client_path.clone().unwrap_or_default().into());
    win.set_vnc_path(cfg.programs.vnc_client_path.clone().unwrap_or_default().into());
    win.set_winscp_path(cfg.programs.winscp_path.clone().unwrap_or_default().into());
    win.set_db_path(cfg.programs.db_client_path.clone().unwrap_or_default().into());
    win.set_db_args(cfg.programs.db_args_template.clone().into());
    win.set_max_tabs(cfg.general.max_tabs.to_string().into());
    win.set_cache_ttl(cfg.general.info_cache_ttl.to_string().into());
    win.set_workers(cfg.general.info_parallel_workers.to_string().into());
    win.set_logs_dir(paths::data_dir().display().to_string().into());
    win.set_theme_idx(match cfg.general.theme.as_str() {
        "light" => 0,
        "dark" => 1,
        _ => 2,
    });
    win.set_history_idx(if cfg.general.history_mode == "persistent" { 1 } else { 0 });
    win.set_vnc_mode_idx(if cfg.builtin.vnc_start_mode == "fullscreen" { 1 } else { 0 });
    win.set_vnc_depth_idx(match cfg.builtin.vnc_default_depth {
        8 => 0,
        16 => 1,
        _ => 2,
    });
    win.set_vnc_port(cfg.connection.vnc_port.to_string().into());
    win.set_vnc_quality_idx(
        ["Auto", "High", "Medium", "Low", "Custom"]
            .iter()
            .position(|q| *q == cfg.vnc_preview.quality)
            .unwrap_or(0) as i32,
    );
    win.set_vnc_level_idx(
        ["rgb111", "rgb222", "pal8", "full"]
            .iter()
            .position(|l| *l == cfg.vnc_preview.color_level)
            .unwrap_or(1) as i32,
    );

    let weak_main = ui.as_weak();
    win.on_open_logs({
        let weak_main = weak_main.clone();
        move || {
            if let Some(main_ui) = weak_main.upgrade() {
                open_logs_viewer(&main_ui);
            }
        }
    });
    let weak = win.as_weak();
    win.on_save_requested(move || {
        let Some(win) = weak.upgrade() else { return };
        let Some(main_ui) = weak_main.upgrade() else { return };
        if save_settings(&win, &main_ui) {
            win.hide().ok();
        }
    });
    let weak_main2 = ui.as_weak();
    let weak = win.as_weak();
    win.on_apply_requested(move || {
        let Some(win) = weak.upgrade() else { return };
        let Some(main_ui) = weak_main2.upgrade() else { return };
        save_settings(&win, &main_ui);
    });
    win.show().ok();
}

/// Показ главного окна с возвратом фокуса ввода (после скрытия/мастера).
fn show_main(ui: &CashControlWindow) {
    ui.show().ok();
    ui.invoke_focus_input();
}

// ── Команды касс: меню на тулбаре, выполнение по SSH (паритет
// actions_registry/command_loader v3, только SSH-шаги), конструктор ──

thread_local! {
    static CMD_EDITOR: RefCell<Option<slint::Weak<CommandEditorWindow>>> = const { RefCell::new(None) };
    static CMD_RESULT: RefCell<Option<slint::Weak<CommandResultWindow>>> = const { RefCell::new(None) };
}

/// Состояние конструктора: список файлов, выбор, режим редактирования.
struct EditorState {
    items: Vec<(std::path::PathBuf, String)>,
    index: i32,
    editing: bool,
    original: Option<std::path::PathBuf>,
}

fn open_commands_menu(ui: &CashControlWindow) {
    let cmds = commands::load_all();
    let entries: Vec<CommandEntry> = cmds
        .iter()
        .map(|c| CommandEntry {
            name: c.name.clone().into(),
            description: c.label().into(),
            confirm: c.requires_confirmation,
        })
        .collect();
    ui.set_command_list(ModelRc::from(Rc::new(VecModel::from(entries))));
    ui.set_commands_open(true);
}

fn run_command(ui: &CashControlWindow, idx: i32) {
    let ip = active_ip(ui);
    if ip.is_empty() {
        notify(ui, "!", "Команды: нет активной вкладки с IP");
        return;
    }
    let Some(cmd) = commands::load_all().into_iter().nth(idx.max(0) as usize) else {
        return;
    };
    logging::info("commands", &format!("выполнение: {} на {ip}", cmd.name));
    notify(ui, "…", &format!("{ip}: {} — выполнение…", cmd.label()));

    let (cfg, passwords) = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        (a.cfg.connection.clone(), a.passwords.clone())
    });
    let weak = ui.as_weak();
    let ip2 = ip.clone();
    std::thread::Builder::new()
        .name(format!("cc-cmd:{ip}"))
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(async move {
                let (events, _rx) = cc_ssh::EventBus::new(1);
                let ssh = cc_ssh::SshSession::new(
                    ip2.clone(),
                    cfg.ssh_port,
                    cfg.ssh_login.clone(),
                    passwords,
                    paths::known_hosts_file(),
                    std::sync::Arc::new(cc_ssh::session::AutoTrustGate),
                    events,
                    std::time::Duration::from_secs_f64(cfg.connect_timeout.max(1.0)),
                    std::time::Duration::from_secs(cmd.timeout.max(1)),
                    2,
                    Some(std::time::Duration::from_secs(15)),
                    3,
                    std::time::Duration::from_millis(300),
                );
                let mut out = String::new();
                let mut errors = String::new();
                let ok = if let Err(e) = ssh.connect().await {
                    errors = format!("SSH: {e}");
                    false
                } else {
                    let mut ok = true;
                    for step in &cmd.steps {
                        out.push_str(&format!("$ {}\n", step.command));
                        match ssh
                            .exec(&step.command, Some(std::time::Duration::from_secs(cmd.timeout.max(1))))
                            .await
                        {
                            Ok(r) => {
                                let so = String::from_utf8_lossy(&r.stdout);
                                let se = String::from_utf8_lossy(&r.stderr);
                                if !so.trim().is_empty() {
                                    out.push_str(so.trim_end());
                                    out.push('\n');
                                }
                                if !se.trim().is_empty() {
                                    out.push_str(se.trim_end());
                                    out.push('\n');
                                }
                                if r.exit_code != 0 && !step.allow_failure {
                                    ok = false;
                                    out.push_str(&format!("[шаг завершился с кодом {}]\n", r.exit_code));
                                    errors = format!(
                                        "шаг «{}» завершился с кодом {}",
                                        step.label, r.exit_code
                                    );
                                    break;
                                }
                            }
                            Err(_e) if step.ignore_disconnect => {
                                // Обрыв после команды — ожидаемо (reboot).
                                out.push_str("соединение оборвано после шага — продолжаем\n");
                            }
                            Err(e) => {
                                ok = false;
                                errors = format!("шаг «{}»: {e}", step.label);
                                break;
                            }
                        }
                    }
                    ok
                };
                logging::audit(
                    "action",
                    &cmd.name,
                    &ip2,
                    if ok { "success" } else { "failure" },
                    &errors,
                );
                let title = cmd.label();
                let show = cmd.show_output;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        if show {
                            show_command_result(&title, ok, &out, &errors);
                        } else if ok {
                            notify(&ui, "+", &format!("{ip2}: {title} — выполнено"));
                        } else {
                            notify(&ui, "!", &format!("{ip2}: {title}: {errors}"));
                        }
                    }
                });
            });
        })
        .expect("spawn cmd thread");
}

fn show_command_result(title: &str, ok: bool, out: &str, errors: &str) {
    let mut content = out.to_string();
    if !ok && !errors.is_empty() {
        content.push_str(&format!("\n— ОШИБКА —\n{errors}\n"));
    }
    if content.is_empty() {
        content = "(вывод пуст)\n".into();
    }
    if let Some(w) = CMD_RESULT.with(|c| c.borrow().as_ref().and_then(|w| w.upgrade())) {
        w.set_result_title(title.into());
        w.set_ok(ok);
        w.set_content(content.into());
        w.show().ok();
        return;
    }
    let Ok(win) = CommandResultWindow::new() else { return };
    win.set_result_title(title.into());
    win.set_ok(ok);
    win.set_content(content.into());
    let weak = win.as_weak();
    win.on_closed(move || {
        if let Some(w) = weak.upgrade() {
            w.hide().ok();
        }
    });
    win.show().ok();
    CMD_RESULT.with(|c| *c.borrow_mut() = Some(win.as_weak()));
}

fn editor_form(cmd: Option<&commands::JsonCommand>) -> CommandFormItem {
    match cmd {
        Some(c) => CommandFormItem {
            name: c.name.clone().into(),
            description: c.description.clone().into(),
            timeout: c.timeout.to_string().into(),
            confirm: c.requires_confirmation,
            show_output: c.show_output,
            commands: c.commands.join("\n").into(),
        },
        None => CommandFormItem {
            name: "".into(),
            description: "".into(),
            timeout: "30".into(),
            confirm: false,
            show_output: true,
            commands: "".into(),
        },
    }
}

/// Перечитать список JSON-команд и форму выбранной.
fn editor_refresh(win: &CommandEditorWindow, state: &Rc<RefCell<EditorState>>) {
    let mut st = state.borrow_mut();
    st.items = commands::list_json_files();
    let names: Vec<SharedString> = st.items.iter().map(|(_, n)| n.clone().into()).collect();
    win.set_items(ModelRc::from(Rc::new(VecModel::from(names))));
    if st.index >= st.items.len() as i32 {
        st.index = st.items.len() as i32 - 1;
    }
    win.set_item_index(st.index);
    let form = st
        .items
        .get(st.index.max(0) as usize)
        .and_then(|(p, _)| commands::load_json_file(p));
    win.set_form(editor_form(form.as_ref()));
}

fn open_command_editor(_ui: &CashControlWindow) {
    if let Some(w) = CMD_EDITOR.with(|c| c.borrow().as_ref().and_then(|w| w.upgrade())) {
        w.show().ok();
        return;
    }
    let Ok(win) = CommandEditorWindow::new() else { return };
    let state: Rc<RefCell<EditorState>> = Rc::new(RefCell::new(EditorState {
        items: vec![],
        index: -1,
        editing: false,
        original: None,
    }));
    win.set_form(editor_form(None));

    win.on_selected({
        let state = state.clone();
        let weak = win.as_weak();
        move |i| {
            let Some(win) = weak.upgrade() else { return };
            state.borrow_mut().index = i;
            win.set_item_index(i);
            win.set_delete_armed(false);
            let f = state
                .borrow()
                .items
                .get(i.max(0) as usize)
                .and_then(|(p, _)| commands::load_json_file(p));
            win.set_form(editor_form(f.as_ref()));
        }
    });
    win.on_new_command({
        let state = state.clone();
        let weak = win.as_weak();
        move || {
            let Some(win) = weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.editing = true;
            st.original = None;
            st.index = -1;
            win.set_item_index(-1);
            win.set_editing(true);
            win.set_form(editor_form(None));
            win.set_form_error("".into());
            win.set_delete_armed(false);
        }
    });
    win.on_edit_command({
        let state = state.clone();
        let weak = win.as_weak();
        move || {
            let Some(win) = weak.upgrade() else { return };
            let idx = win.get_item_index().max(0) as usize;
            let mut st = state.borrow_mut();
            st.editing = true;
            st.original = st.items.get(idx).map(|(p, _)| p.clone());
            win.set_editing(true);
            win.set_form_error("".into());
        }
    });
    win.on_cancel_edit({
        let state = state.clone();
        let weak = win.as_weak();
        move || {
            let Some(win) = weak.upgrade() else { return };
            {
                let mut st = state.borrow_mut();
                st.editing = false;
                st.original = None;
            }
            win.set_editing(false);
            editor_refresh(&win, &state);
            win.set_form_error("".into());
        }
    });
    win.on_save_requested({
        let state = state.clone();
        let weak = win.as_weak();
        move || {
            let Some(win) = weak.upgrade() else { return };
            let form = win.get_form();
            let name = form.name.trim().to_string();
            if name.is_empty() {
                win.set_form_error("Поле «Имя (ID)» обязательно".into());
                return;
            }
            let lines: Vec<String> = form
                .commands
                .lines()
                .map(|l| l.trim_end().to_string())
                .filter(|l| !l.trim().is_empty())
                .collect();
            if lines.is_empty() {
                win.set_form_error("Нужна хотя бы одна команда".into());
                return;
            }
            let timeout = form.timeout.trim().parse::<u64>().unwrap_or(30).clamp(5, 600);
            let cmd = commands::JsonCommand {
                name,
                description: form.description.trim().to_string(),
                timeout,
                requires_confirmation: form.confirm,
                show_output: form.show_output,
                command_type: "ssh".into(),
                commands: lines,
            };
            let original = state.borrow().original.clone();
            match commands::save_json(&cmd, original.as_deref()) {
                Ok(path) => {
                    logging::audit("ui", "command_save", "", "success", &cmd.name);
                    {
                        let mut st = state.borrow_mut();
                        st.editing = false;
                        st.original = None;
                    }
                    win.set_editing(false);
                    win.set_form_error("".into());
                    editor_refresh(&win, &state);
                    let mut st = state.borrow_mut();
                    if let Some(i) = st.items.iter().position(|(p, _)| p == &path) {
                        st.index = i as i32;
                        win.set_item_index(i as i32);
                    }
                }
                Err(e) => win.set_form_error(format!("Сохранение не удалось: {e}").into()),
            }
        }
    });
    win.on_delete_command({
        let state = state.clone();
        let weak = win.as_weak();
        move || {
            let Some(win) = weak.upgrade() else { return };
            // Двухступенчатое удаление вместо диалога: первый клик
            // взводит «Точно?», второй — удаляет.
            if !win.get_delete_armed() {
                win.set_delete_armed(true);
                return;
            }
            win.set_delete_armed(false);
            let idx = win.get_item_index().max(0) as usize;
            let path = state.borrow().items.get(idx).map(|(p, _)| p.clone());
            if let Some(p) = path {
                if let Err(e) = commands::delete_json(&p) {
                    win.set_form_error(format!("Удаление не удалось: {e}").into());
                    return;
                }
                logging::audit(
                    "ui",
                    "command_delete",
                    "",
                    "success",
                    &p.display().to_string(),
                );
                state.borrow_mut().index = -1;
                editor_refresh(&win, &state);
            }
        }
    });
    win.on_closed({
        let weak = win.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                w.hide().ok();
            }
        }
    });
    editor_refresh(&win, &state);
    win.show().ok();
    CMD_EDITOR.with(|c| *c.borrow_mut() = Some(win.as_weak()));
}

// ── Виртуальная клавиатура кассы (паритет virtual_keyboard.py v3) ──

thread_local! {
    static KB_WIN: RefCell<Option<slint::Weak<KeyboardWindow>>> = const { RefCell::new(None) };
    static KB_LAYOUT: RefCell<String> = const { RefCell::new(String::new()) };
    static HELP_WIN: RefCell<Option<slint::Weak<HelpWindow>>> = const { RefCell::new(None) };
}

/// Справка: единственное окно, переиспользуется; page — с какой
/// страницы открыть (None — с первой).
fn open_help(page: Option<usize>) {
    let page = page.unwrap_or(0).min(help::PAGES.len() - 1);
    if let Some(w) = HELP_WIN.with(|c| c.borrow().as_ref().and_then(|w| w.upgrade())) {
        help_show_page(&w, page);
        w.show().ok();
        return;
    }
    let Ok(win) = HelpWindow::new() else { return };
    let sections: Vec<SharedString> = help::PAGES.iter().map(|p| p.title.into()).collect();
    win.set_sections(ModelRc::from(Rc::new(VecModel::<SharedString>::from(sections))));
    win.on_page_changed({
        let weak = win.as_weak();
        move |idx| {
            if let Some(w) = weak.upgrade() {
                help_show_page(&w, idx.max(0) as usize);
            }
        }
    });
    HELP_WIN.with(|c| *c.borrow_mut() = Some(win.as_weak()));
    help_show_page(&win, page);
    win.show().ok();
}

fn help_show_page(win: &HelpWindow, page: usize) {
    let Some(p) = help::PAGES.get(page) else { return };
    win.set_page_index(page as i32);
    let lines: Vec<HelpLine> = p
        .lines
        .iter()
        .map(|l| HelpLine { style: l.style.into(), text: l.text.into() })
        .collect();
    win.set_lines(ModelRc::from(Rc::new(VecModel::<HelpLine>::from(lines))));
}

/// Модель клавиатуры активной кассы (строка «Клавиатура» из карточки
/// оборудования). Нет данных — пустая строка, раскладка вручную.
fn keyboard_model_of(ui: &CashControlWindow) -> String {
    let ip = active_ip(ui);
    APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        let Some(cards) = a.cards.get(&ip) else { return String::new() };
        cards
            .hardware
            .iter()
            .find(|r| r.label == "Клавиатура")
            .map(|r| r.value.clone())
            .unwrap_or_default()
    })
}

fn kb_buttons_model(buttons: &[keyboard::KeyBtn], cols: usize) -> Vec<KbBtn> {
    buttons
        .iter()
        .enumerate()
        .map(|(i, b)| KbBtn {
            text: b.text.clone().into(),
            action: b.action.clone().into(),
            row: (i / cols.max(1)) as i32,
            col: (i % cols.max(1)) as i32,
        })
        .collect()
}

fn kb_set_layout(win: &KeyboardWindow, stem: &str) {
    let (_, rows, cols, name) = keyboard::LAYOUTS
        .iter()
        .find(|(s, _, _, _)| *s == stem)
        .copied()
        .unwrap_or((stem, 6, 13, stem));
    let buttons = keyboard::load_layout(stem);
    win.set_buttons(ModelRc::from(Rc::new(VecModel::from(kb_buttons_model(
        &buttons, cols,
    )))));
    win.set_rows(rows as i32);
    win.set_cols(cols as i32);
    win.set_layout_name(name.into());
    KB_LAYOUT.with(|c| *c.borrow_mut() = stem.to_string());
}

/// SSH-команда по живой сессии-подключению: одно соединение на клик —
/// медленно, но надёжно; v3 держала сессию вкладки. Паритет по эффекту.
fn kb_ssh_exec(ip: String, cmd: String, then: impl FnOnce(Result<String, String>) + Send + 'static) {
    let (cfg, passwords) = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        (a.cfg.connection.clone(), a.passwords.clone())
    });
    std::thread::Builder::new()
        .name(format!("cc-kb:{ip}"))
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            let res = rt.block_on(async {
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
                    std::time::Duration::from_secs(10),
                    2,
                    Some(std::time::Duration::from_secs(10)),
                    3,
                    std::time::Duration::from_millis(300),
                );
                ssh.connect().await.map_err(|e| e.to_string())?;
                let r = ssh
                    .exec(&cmd, Some(std::time::Duration::from_secs(8)))
                    .await
                    .map_err(|e| e.to_string())?;
                if r.exit_code == 0 {
                    Ok(String::from_utf8_lossy(&r.stdout).into_owned())
                } else {
                    Err(String::from_utf8_lossy(&r.stderr).trim().to_string())
                }
            });
            then(res);
        })
        .expect("spawn kb thread");
}

fn open_keyboard_window(ui: &CashControlWindow) {
    let ip = active_ip(ui);
    if ip.is_empty() {
        notify(ui, "!", "Клавиатура: нет активной вкладки с IP");
        return;
    }
    let model = keyboard_model_of(ui);
    let stem = keyboard::find_layout_for_keyboard(&model)
        .unwrap_or(keyboard::LAYOUTS[0].0)
        .to_string();

    let (win, fresh) = match KB_WIN.with(|c| c.borrow().as_ref().and_then(|w| w.upgrade())) {
        Some(w) => (w, false),
        None => {
            let Ok(w) = KeyboardWindow::new() else { return };
            let names: Vec<SharedString> = keyboard::LAYOUTS
                .iter()
                .map(|(_, _, _, n)| n.to_string().into())
                .collect();
            w.set_layout_names(ModelRc::from(Rc::new(VecModel::from(names))));
            w.set_ip(ip.clone().into());
            w.on_layout_switch({
                let weak = w.as_weak();
                move |i| {
                    if let Some(win) = weak.upgrade() {
                        if let Some((stem, ..)) = keyboard::LAYOUTS.get(i.max(0) as usize) {
                            kb_set_layout(&win, stem);
                        }
                    }
                }
            });
            w.on_edit_mode({
                let weak = w.as_weak();
                move |on| {
                    if let Some(win) = weak.upgrade() {
                        if !on {
                            // выход из режима правки: снять выделение
                            win.set_selected(-1);
                        }
                    }
                }
            });
            w.on_key_click({
                let weak = w.as_weak();
                move |idx| {
                    let Some(win) = weak.upgrade() else { return };
                    let Some(btn) = win.get_buttons().row_data(idx.max(0) as usize) else {
                        return;
                    };
                    let action = btn.action.to_string();
                    if action.trim().is_empty() {
                        return;
                    }
                    let Some(cmd) = keyboard::build_xdotool_cmd(&action) else {
                        return;
                    };
                    let ip = win.get_ip().to_string();
                    win.set_status("отправляю…".into());
                    let weak2 = win.as_weak();
                    kb_ssh_exec(ip, cmd, move |res| {
                        if let Some(win) = weak2.upgrade() {
                            match &res {
                                Ok(_) => win.set_status("готово".into()),
                                Err(e) => win.set_status(
                                    format!("ошибка: {}", e.chars().take(40).collect::<String>())
                                        .into(),
                                ),
                            }
                        }
                    });
                }
            });
            w.on_edit_apply({
                let weak = w.as_weak();
                move || {
                    let Some(win) = weak.upgrade() else { return };
                    let idx = win.get_selected();
                    if idx < 0 {
                        return;
                    }
                    let stem = KB_LAYOUT.with(|c| c.borrow().clone());
                    let mut buttons = keyboard::load_layout(&stem);
                    let i = idx as usize;
                    if i < buttons.len() {
                        buttons[i].text = win.get_edit_label().to_string();
                        buttons[i].action = win.get_edit_action().to_string();
                        if let Err(e) = keyboard::save_layout(&stem, &buttons) {
                            win.set_status(format!("сохранение: {e}").into());
                            return;
                        }
                        let (_, _, cols, _) = keyboard::LAYOUTS
                            .iter()
                            .find(|(s, ..)| *s == stem)
                            .copied()
                            .unwrap_or((stem.as_str(), 6, 13, ""));
                        win.set_buttons(ModelRc::from(Rc::new(VecModel::from(
                            kb_buttons_model(&buttons, cols),
                        ))));
                        win.set_status("сохранено".into());
                    }
                }
            });
            w.on_closed({
                let weak = w.as_weak();
                move || {
                    if let Some(win) = weak.upgrade() {
                        win.hide().ok();
                    }
                }
            });
            (w, true)
        }
    };
    if fresh || win.get_layout_name().is_empty() {
        kb_set_layout(&win, &stem);
    }
    // Проверка xdotool на кассе (паритет _ensure_xdotool): проверка +
    // установка через tce-load на TinyCore.
    win.set_status("проверяю xdotool…".into());
    let weak = win.as_weak();
    kb_ssh_exec(
        ip,
        "which xdotool > /dev/null 2>&1 && echo OK || tce-load -i xdotool.tcz 2>/dev/null && echo OK || echo FAIL".into(),
        move |res| {
            if let Some(win) = weak.upgrade() {
                match res {
                    Ok(out) if out.contains("OK") => win.set_status("готово".into()),
                    Ok(_) => win.set_status("xdotool недоступен".into()),
                    Err(e) => win.set_status(format!("ошибка: {}", e.chars().take(40).collect::<String>()).into()),
                }
            }
        },
    );
    win.show().ok();
    KB_WIN.with(|c| *c.borrow_mut() = Some(win.as_weak()));
}

// ── Просмотр логов (паритет logs_viewer.py) ──
thread_local! {
    static LOGS_WIN: RefCell<Option<slint::Weak<LogsWindow>>> = const { RefCell::new(None) };
}

const LOG_TAIL_BYTES: u64 = 1024 * 1024;

fn logs_reload(win: &LogsWindow) {
    let files = logging::list_files();
    let names: Vec<SharedString> = files
        .iter()
        .map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
                .into()
        })
        .collect();
    win.set_files(ModelRc::from(Rc::new(VecModel::from(names))));
    let idx = (win.get_file_index().max(0) as usize).min(files.len().saturating_sub(1));
    win.set_file_index(idx as i32);
    logs_load_content(win, files.get(idx));
}

fn logs_load_content(win: &LogsWindow, path: Option<&std::path::PathBuf>) {
    let raw = path.map(|p| logging::read_tail(p, LOG_TAIL_BYTES)).unwrap_or_default();
    // Фильтр по уровню: «Все»=0, ERROR=1, WARNING=2, INFO=3, DEBUG=4.
    let min = match win.get_level_index() {
        1 => logging::Level::Error,
        2 => logging::Level::Warning,
        3 => logging::Level::Info,
        4 => logging::Level::Debug,
        _ => {
            // «Все» или нераспознано: только текстовый поиск.
            apply_search(&raw, &win.get_search());
            return;
        }
    };
    let search = win.get_search().to_lowercase();
    let mut out = String::new();
    for line in raw.lines() {
        // Формат: ts | LEVEL | module | message
        let level = line
            .split('|')
            .nth(1)
            .and_then(logging::Level::parse);
        if level.is_none_or(|l| l < min) {
            continue;
        }
        if !search.is_empty() && !line.to_lowercase().contains(&search) {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    win.set_content(out.into());
}

fn apply_search(raw: &str, search: &str) -> String {
    if search.is_empty() {
        return raw.to_string();
    }
    let s = search.to_lowercase();
    raw.lines()
        .filter(|l| l.to_lowercase().contains(&s))
        .fold(String::new(), |mut acc, l| {
            acc.push_str(l);
            acc.push('\n');
            acc
        })
}

fn open_logs_viewer(ui: &CashControlWindow) {
    let _ = ui; // окно самостоятельное, главное держим для контекста
    if let Some(w) = LOGS_WIN.with(|c| c.borrow().as_ref().and_then(|w| w.upgrade())) {
        logs_reload(&w);
        w.show().ok();
        return;
    }
    let Ok(win) = LogsWindow::new() else { return };
    win.set_files(ModelRc::from(Rc::new(VecModel::<SharedString>::from(vec![]))));
    win.on_refresh({
        let weak = win.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                logs_reload(&w);
            }
        }
    });
    win.on_file_changed({
        let weak = win.as_weak();
        move |i| {
            if let Some(w) = weak.upgrade() {
                w.set_file_index(i);
                let files = logging::list_files();
                logs_load_content(&w, files.get(i.max(0) as usize));
            }
        }
    });
    win.on_level_changed({
        let weak = win.as_weak();
        move |i| {
            if let Some(w) = weak.upgrade() {
                w.set_level_index(i);
                let files = logging::list_files();
                let idx = w.get_file_index().max(0) as usize;
                logs_load_content(&w, files.get(idx));
            }
        }
    });
    win.on_open_folder(|| {
        let _ = std::process::Command::new("explorer").arg(logging::logs_dir().as_os_str()).spawn();
    });
    win.on_search_changed({
        let weak = win.as_weak();
        move |_| {
            if let Some(w) = weak.upgrade() {
                let files = logging::list_files();
                let idx = w.get_file_index().max(0) as usize;
                logs_load_content(&w, files.get(idx));
            }
        }
    });
    logs_reload(&win);
    win.show().ok();
    LOGS_WIN.with(|c| *c.borrow_mut() = Some(win.as_weak()));
}

/// Мастер первого запуска: паритет is_first_launch (setup_completed=false).
fn open_wizard(ui: &CashControlWindow) {
    let cfg = APP.with(|c| c.borrow().as_ref().unwrap().cfg.clone());
    let win = WizardWindow::new().expect("wizard window");
    win.set_version(env!("CARGO_PKG_VERSION").into());
    win.set_ssh_login(cfg.connection.ssh_login.clone().into());
    win.set_ssh_port(cfg.connection.ssh_port.to_string().into());
    win.set_db_login(cfg.connection.db_login.clone().into());
    win.set_db_port(cfg.connection.db_port.to_string().into());
    // Существующие пароли (повторный запуск мастера) — показываем.
    if let Ok(key) = keystore::load_master_key() {
        win.set_ssh_pwds(
            keystore::decrypt_passwords(&cfg.connection.ssh_passwords_encrypted, &key)
                .join("\n")
                .into(),
        );
        win.set_db_pwds(
            keystore::decrypt_passwords(&cfg.connection.db_passwords_encrypted, &key)
                .join("\n")
                .into(),
        );
    }

    win.on_check_requested({
        let weak = win.as_weak();
        move || {
            let Some(win) = weak.upgrade() else { return };
            let ip = win.get_check_ip().trim().to_string();
            if ip.is_empty() {
                win.set_check_error("Укажите IP кассы".into());
                return;
            }
            win.set_check_error("".into());
            win.set_check_result("Проверка…".into());
            let login = win.get_ssh_login().trim().to_string();
            let port: u16 = win.get_ssh_port().trim().parse().unwrap_or(22);
            let passwords: Vec<String> = win
                .get_ssh_pwds()
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            let weak = win.as_weak();
            std::thread::Builder::new()
                .name(format!("cc-app-check:{ip}"))
                .spawn(move || {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("tokio runtime");
                    let ok = rt.block_on(async {
                        let (events, _rx) = cc_ssh::EventBus::new(1);
                        let ssh = cc_ssh::SshSession::new(
                            ip.clone(),
                            port,
                            login,
                            passwords,
                            paths::known_hosts_file(),
                            std::sync::Arc::new(cc_ssh::session::AutoTrustGate),
                            events,
                            std::time::Duration::from_secs(10),
                            std::time::Duration::from_secs(10),
                            2,
                            Some(std::time::Duration::from_secs(15)),
                            3,
                            std::time::Duration::from_millis(300),
                        );
                        ssh.connect().await
                    });
                    let _ = slint::invoke_from_event_loop(move || {
                        let Some(win) = weak.upgrade() else { return };
                        match ok {
                            Ok(fp) => {
                                win.set_check_error("".into());
                                win.set_check_result(
                                    format!("Подключение успешно (ключ {fp})").into(),
                                );
                            }
                            Err(e) => {
                                win.set_check_result("".into());
                                win.set_check_error(format!("Ошибка: {e}").into());
                            }
                        }
                    });
                })
                .expect("spawn check thread");
        }
    });

    // Существующие пути программ.
    win.set_ssh_path(cfg.programs.ssh_client_path.clone().unwrap_or_default().into());
    win.set_vnc_path(cfg.programs.vnc_client_path.clone().unwrap_or_default().into());
    win.set_winscp_path(cfg.programs.winscp_path.clone().unwrap_or_default().into());

    // Автоопределение по soft/: заполняем только пустые поля.
    win.on_auto_find({
        let weak = win.as_weak();
        move || {
            let Some(win) = weak.upgrade() else { return };
            let soft = paths::soft_dir();
            let mut found: Vec<String> = vec![];
            let mut missing: Vec<String> = vec![];
            for (name, candidates, set) in [
                ("KiTTY", vec!["kitty.exe"], win.get_ssh_path().trim().is_empty()),
                ("VNC", vec!["vncviewer_new.exe", "vncviewer.exe"], win.get_vnc_path().trim().is_empty()),
                ("WinSCP", vec!["WinSCP.exe"], win.get_winscp_path().trim().is_empty()),
            ] {
                let found_path = if set {
                    candidates.iter().find_map(|c| {
                        let p = soft.join(c);
                        p.is_file().then_some(p)
                    })
                } else {
                    None
                };
                match found_path {
                    Some(p) => {
                        found.push(format!("{name}: {}", p.display()));
                        match name {
                            "KiTTY" => win.set_ssh_path(p.display().to_string().into()),
                            "VNC" => win.set_vnc_path(p.display().to_string().into()),
                            _ => win.set_winscp_path(p.display().to_string().into()),
                        }
                    }
                    None => missing.push(name.to_string()),
                }
            }
            let status = match (found.is_empty(), missing.is_empty()) {
                (true, true) => "Ничего не найдено".to_string(),
                (true, false) => format!("Не найдено: {}", missing.join(", ")),
                (false, false) => format!(
                    "Найдено: {}; не найдено: {}",
                    found.join(", "),
                    missing.join(", ")
                ),
                (false, true) => format!("Найдено: {}", found.join(", ")),
            };
            win.set_auto_status(status.into());
        }
    });

    win.on_save_requested({
        let weak = win.as_weak();
        let weak_main = ui.as_weak();
        move || {
            let Some(win) = weak.upgrade() else { return };
            let Some(main_ui) = weak_main.upgrade() else { return };
            if save_wizard(&win, &main_ui) {
                // Главное окно было скрыто на время мастера.
                show_main(&main_ui);
                win.hide().ok();
                notify(&main_ui, "+", "Первичная настройка завершена");
            }
        }
    });
    // Системный крестик: паритет v3 — мастер отменён, приложение
    // завершается (sys.exit(0)), главное окно не показывается.
    win.window().on_close_requested(|| {
        slint::quit_event_loop().ok();
        slint::CloseRequestResponse::HideWindow
    });
    // «Выход» — то же, без сохранения.
    let weak_exit = win.as_weak();
    win.on_exit_requested(move || {
        if let Some(win) = weak_exit.upgrade() {
            win.hide().ok();
        }
        slint::quit_event_loop().ok();
    });
    win.show().ok();
}

fn save_wizard(win: &WizardWindow, main_ui: &CashControlWindow) -> bool {
    // Шифрование паролей: при первом запуске создаём keystore.
    let (key, created) = match keystore::ensure_master_key() {
        Ok(k) => (k, false),
        Err(e) => {
            notify(main_ui, "!", &format!("Мастер: {e}"));
            return false;
        }
    };
    let _ = created;
    let enc = |text: &str| -> Vec<String> {
        keystore::encrypt_passwords(
            &text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>(),
            &key,
        )
    };

    let path = paths::config_file();
    let old_text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut v: serde_json::Value = serde_json::from_str(&old_text)
        .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
    if !v.is_object() {
        v = serde_json::Value::Object(serde_json::Map::new());
    }
    let conn = v
        .as_object_mut()
        .unwrap()
        .entry("connection")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let conn = conn.as_object_mut().unwrap();
    conn.insert("ssh_login".into(), serde_json::Value::String(win.get_ssh_login().trim().to_string()));
    conn.insert("ssh_port".into(), serde_json::Value::Number(parse_u32(&win.get_ssh_port(), 22, 1, 65535).into()));
    conn.insert("db_login".into(), serde_json::Value::String(win.get_db_login().trim().to_string()));
    conn.insert("db_port".into(), serde_json::Value::Number(parse_u32(&win.get_db_port(), 5432, 1, 65535).into()));
    conn.insert(
        "ssh_passwords_encrypted".into(),
        serde_json::Value::Array(enc(&win.get_ssh_pwds()).into_iter().map(serde_json::Value::String).collect()),
    );
    conn.insert(
        "db_passwords_encrypted".into(),
        serde_json::Value::Array(enc(&win.get_db_pwds()).into_iter().map(serde_json::Value::String).collect()),
    );
    let prog = v
        .as_object_mut()
        .unwrap()
        .entry("programs")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let prog = prog.as_object_mut().unwrap();
    let opt = |sv: SharedString| -> serde_json::Value {
        let t = sv.trim().to_string();
        if t.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::Value::String(t)
        }
    };
    prog.insert("ssh_client_path".into(), opt(win.get_ssh_path()));
    prog.insert("vnc_client_path".into(), opt(win.get_vnc_path()));
    prog.insert("winscp_path".into(), opt(win.get_winscp_path()));
    let gen = v
        .as_object_mut()
        .unwrap()
        .entry("general")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    gen.as_object_mut().unwrap().insert("setup_completed".into(), serde_json::Value::Bool(true));

    let data = serde_json::to_string_pretty(&v).unwrap_or_default();
    if !old_text.is_empty() {
        let _ = std::fs::write(path.with_extension("json.bak"), &old_text);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, &data).and_then(|_| std::fs::rename(&tmp, &path)).is_err() {
        notify(main_ui, "!", "Мастер: не удалось записать настройки");
        return false;
    }

    let cfg = config::load();
    let passwords = keystore::load_master_key()
        .map(|k| keystore::decrypt_passwords(&cfg.connection.ssh_passwords_encrypted, &k))
        .unwrap_or_default();
    APP.with(|c| {
        let mut a = c.borrow_mut();
        let a = a.as_mut().unwrap();
        a.cfg = cfg;
        a.passwords = passwords;
    });
    true
}

fn parse_u32(v: &str, def: u32, lo: u32, hi: u32) -> u32 {
    v.trim()
        .parse::<f64>()
        .map(|x| x.round().clamp(lo as f64, hi as f64) as u32)
        .unwrap_or(def)
}

/// Обновление известных полей settings.json через serde_json::Value —
/// неизвестные python-поля сохраняются. Атомарная запись + .bak
/// (паритет config_manager.py save).
fn save_settings(win: &SettingsWindow, main_ui: &CashControlWindow) -> bool {
    let path = paths::config_file();
    let old_text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut v: serde_json::Value = serde_json::from_str(&old_text)
        .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
    if !v.is_object() {
        v = serde_json::Value::Object(serde_json::Map::new());
    }

    let ssh_port = parse_u32(&win.get_ssh_port(), 22, 1, 65535);
    let db_port = parse_u32(&win.get_db_port(), 5432, 1, 65535);
    let timeout = win
        .get_timeout()
        .trim()
        .parse::<f64>()
        .map(|x| x.clamp(5.0, 300.0))
        .unwrap_or(10.0);
    let max_tabs = parse_u32(&win.get_max_tabs(), 15, 1, 50) as i64;
    let cache_ttl = parse_u32(&win.get_cache_ttl(), 300, 10, 3600) as i64;

    let conn = v
        .as_object_mut()
        .unwrap()
        .entry("connection")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let conn = conn.as_object_mut().unwrap();
    let str_val = |s: String| serde_json::Value::String(s);
    conn.insert("ssh_login".into(), str_val(win.get_ssh_login().trim().to_string()));
    conn.insert("ssh_port".into(), serde_json::Value::Number(ssh_port.into()));
    conn.insert("ssh_confirm_first_key".into(), serde_json::Value::Bool(win.get_confirm_key()));
    conn.insert("db_login".into(), str_val(win.get_db_login().trim().to_string()));
    conn.insert("db_port".into(), serde_json::Value::Number(db_port.into()));
    conn.insert("timeout".into(), serde_json::Value::Number(
        serde_json::Number::from_f64(timeout).unwrap_or(10.into()),
    ));
    conn.insert(
        "vnc_port".into(),
        serde_json::Value::Number(parse_u32(&win.get_vnc_port(), 5900, 1, 65535).into()),
    );

    // Пароли: пустое поле — не трогаем существующие.
    if let Ok(key) = keystore::load_master_key() {
        let enc = |text: &str, old_tokens: &[String]| -> serde_json::Value {
            let list: Vec<String> = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            if list.is_empty() {
                return serde_json::Value::Array(
                    old_tokens.iter().map(|t| str_val(t.clone())).collect(),
                );
            }
            serde_json::Value::Array(
                keystore::encrypt_passwords(&list, &key)
                    .into_iter()
                    .map(str_val)
                    .collect(),
            )
        };
        let old_ssh = if win.get_ssh_pwds().is_empty() {
            APP.with(|c| c.borrow().as_ref().unwrap().cfg.connection.ssh_passwords_encrypted.clone())
        } else {
            vec![]
        };
        let old_db = if win.get_db_pwds().is_empty() {
            APP.with(|c| c.borrow().as_ref().unwrap().cfg.connection.db_passwords_encrypted.clone())
        } else {
            vec![]
        };
        conn.insert("ssh_passwords_encrypted".into(), enc(&win.get_ssh_pwds(), &old_ssh));
        conn.insert("db_passwords_encrypted".into(), enc(&win.get_db_pwds(), &old_db));
    }

    let prog = v
        .as_object_mut()
        .unwrap()
        .entry("programs")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let prog = prog.as_object_mut().unwrap();
    let opt = |s: SharedString| -> serde_json::Value {
        let t = s.trim().to_string();
        if t.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::Value::String(t)
        }
    };
    prog.insert("ssh_client_path".into(), opt(win.get_ssh_path()));
    prog.insert("vnc_client_path".into(), opt(win.get_vnc_path()));
    prog.insert("winscp_path".into(), opt(win.get_winscp_path()));
    prog.insert("db_client_path".into(), opt(win.get_db_path()));
    prog.insert(
        "db_args_template".into(),
        if win.get_db_args().trim().is_empty() {
            str_val("-h {host} -p {db_port} -U {db_login}".into())
        } else {
            str_val(win.get_db_args().trim().to_string())
        },
    );


    let theme_idx = win.get_theme_idx() as usize;
    let history_idx = win.get_history_idx() as usize;
    let gen = v
        .as_object_mut()
        .unwrap()
        .entry("general")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let gen = gen.as_object_mut().unwrap();
    gen.insert("max_tabs".into(), serde_json::Value::Number(max_tabs.into()));
    gen.insert("info_cache_ttl".into(), serde_json::Value::Number(cache_ttl.into()));
    gen.insert(
        "info_parallel_workers".into(),
        serde_json::Value::Number(parse_u32(&win.get_workers(), 4, 1, 8).into()),
    );
    gen.insert(
        "theme".into(),
        str_val(["light", "dark", "auto"][theme_idx.min(2)].to_string()),
    );
    gen.insert(
        "history_mode".into(),
        str_val(["session", "persistent"][history_idx.min(1)].to_string()),
    );

    let builtin = v
        .as_object_mut()
        .unwrap()
        .entry("builtin")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let builtin = builtin.as_object_mut().unwrap();
    builtin.insert(
        "vnc_start_mode".into(),
        str_val(["window", "fullscreen"][(win.get_vnc_mode_idx() as usize).min(1)].to_string()),
    );
    builtin.insert(
        "vnc_default_depth".into(),
        serde_json::Value::Number([8i64, 16, 32][(win.get_vnc_depth_idx() as usize).min(2)].into()),
    );

    let vnc = v
        .as_object_mut()
        .unwrap()
        .entry("vnc_preview")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let vnc = vnc.as_object_mut().unwrap();
    vnc.insert(
        "quality".into(),
        str_val(["Auto", "High", "Medium", "Low", "Custom"][(win.get_vnc_quality_idx() as usize).min(4)].to_string()),
    );
    vnc.insert(
        "color_level".into(),
        str_val(["rgb111", "rgb222", "pal8", "full"][(win.get_vnc_level_idx() as usize).min(3)].to_string()),
    );

    let data = serde_json::to_string_pretty(&v).unwrap_or_default();
    if serde_json::from_str::<serde_json::Value>(&data).is_err() {
        notify(main_ui, "!", "Настройки: ошибка сериализации");
        return false;
    }
    // .bak — последняя хорошая версия (паритет python).
    if !old_text.is_empty() {
        let _ = std::fs::write(path.with_extension("json.bak"), &old_text);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, &data).is_err() {
        notify(main_ui, "!", "Настройки: не удалось записать файл");
        return false;
    }
    if std::fs::rename(&tmp, &path).is_err() {
        notify(main_ui, "!", "Настройки: не удалось заменить файл");
        return false;
    }

    // Перечитываем конфиг и обновляем память приложения.
    let cfg = config::load();
    let passwords = keystore::load_master_key()
        .ok()
        .map(|k| keystore::decrypt_passwords(&cfg.connection.ssh_passwords_encrypted, &k))
        .unwrap_or_default();
    APP.with(|c| {
        let mut a = c.borrow_mut();
        let a = a.as_mut().unwrap();
        a.cfg = cfg;
        a.passwords = passwords;
    });
    notify(main_ui, "+", "Настройки сохранены");
    true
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
    let confirm_first_key = cfg.connection.ssh_confirm_first_key;
    let (cmds, rx, stop) = match &external {
        Some(exe) => vnc::spawn_vnc_external(
            exe.clone(),
            ip.to_string(),
            cfg.connection.vnc_port,
            cfg.connection.clone(),
            passwords,
            !embedded_alive,
            confirm_first_key,
        ),
        None => vnc::spawn_vnc(
            ip.to_string(),
            cfg.connection.vnc_port,
            cfg.connection.clone(),
            passwords,
            depth,
            start_server && !embedded_alive,
            confirm_first_key,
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
            open_vnc_window(ip, depth);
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
            APP.with(|c| {
                let mut a = c.borrow_mut();
                let a = a.as_mut().unwrap();
                let sn = a.vnc_ui.entry(ip.to_string()).or_default();
                sn.fb_w = width as f32;
                sn.fb_h = height as f32;
                sn.state = "connected".into();
                sn.message = "".into();
            });
        }
        vnc::VncUiEvent::Frame { w, h, rgba } => {
            let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                &rgba, w as u32, h as u32,
            );
            APP.with(|c| {
                let mut a = c.borrow_mut();
                let a = a.as_mut().unwrap();
                let sn = a.vnc_ui.entry(ip.to_string()).or_default();
                // Кадр — пересоздаваемый item: модель из одного элемента
                // (см. комментарий в VncView).
                sn.frame = Some(slint::Image::from_rgba8(buf));
                sn.has_frame = true;
                if sn.state != "connected" {
                    sn.state = "connected".into();
                }
            });
        }
        vnc::VncUiEvent::State(state, msg) => {
            APP.with(|c| {
                let mut a = c.borrow_mut();
                let a = a.as_mut().unwrap();
                let sn = a.vnc_ui.entry(ip.to_string()).or_default();
                sn.state = state.into();
                sn.message = msg.into();
            });
        }
        vnc::VncUiEvent::Closed => {
            APP.with(|c| {
                let mut a = c.borrow_mut();
                let a = a.as_mut().unwrap();
                a.vncs.remove(ip);
                a.vnc_ui.remove(ip);
            });
        }
        vnc::VncUiEvent::HostKey { decision, fingerprint, reply } => {
            // Вопрос TOFU VNC-туннеля — тот же диалог главного окна, что
            // и для SSH-вкладок; канал ответа кладём в общий слот.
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
    // Рисуем только активную вкладку; остальное ждёт переключения.
    if is_active {
        let sn = APP.with(|c| c.borrow().as_ref().unwrap().vnc_ui.get(ip).cloned());
        if let Some(sn) = sn {
            sn.apply(&ui);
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
fn open_vnc_window(ip: &str, depth: i32) {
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
        vnc::VncUiEvent::HostKey { decision, fingerprint, reply } => {
            // Вопрос TOFU отдельного окна VNC: показываем в главном окне
            // (свой hostkey-UI в окне VNC не заводили).
            store_hostkey_channel(reply);
            if let Some(ui) = weak.upgrade() {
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



// Встроенный DB Viewer (срез 16): крейт cc-dbviewer — полный порт
// Python db_viewer (native/dbviewer/PORT_NOTES.md). Окно своё, состояния
// не делят с главным окном ничего, кроме настроек, паролей и журнала.
thread_local! {
    // Сильная ссылка на окно: без неё Slint закрывает окно при drop
    // handle, и показ без хранения работает ровно один кадр.
    static DB_VIEWER: RefCell<Option<dbviewer::DbViewer>> = const { RefCell::new(None) };
}

fn open_db_viewer(ui: &CashControlWindow, ip: &str) {
    // Одно окно за раз: предыдущее закрываем, состояние вкладок не
    // переживает переоткрытие — как в python-версии.
    DB_VIEWER.with(|w| *w.borrow_mut() = None);

    let (conn, passwords) = {
        let key = crate::keystore::load_master_key().unwrap_or_default();
        let a = APP.with(|c| c.borrow().as_ref().unwrap().cfg.connection.clone());
        let pw = crate::keystore::decrypt_passwords(&a.db_passwords_encrypted, &key);
        (a, pw)
    };
    // Аудит записей на кассе — в журнал главного окна и в отладочный лог.
    let weak = ui.as_weak();
    let audit: dbviewer::AuditFn = Arc::new(move |ev| {
        let weak = weak.clone();
        let icon = if ev.result == "success" { "+" } else { "!" };
        let msg = format!("{}: {} — {}", ev.action_name, ev.target, ev.detail);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                notify(&ui, icon, &msg);
            }
        });
    });
    let params = dbviewer::ViewerParams {
        host: ip.to_string(),
        port: conn.db_port,
        user: conn.db_login.clone(),
        passwords,
        // None: список баз окно запрашивает само (database=None в toolbar.py:852).
        database: None,
        data_dir: crate::paths::data_dir(),
        audit: Some(audit),
    };
    match dbviewer::DbViewer::new(params) {
        Ok(viewer) => {
            if let Err(e) = viewer.show() {
                notify(ui, "!", &format!("PostgreSQL клиент: {e}"));
                return;
            }
            DB_VIEWER.with(|w| *w.borrow_mut() = Some(viewer));
            notify(ui, "+", &format!("PostgreSQL клиент: {ip}"));
        }
        Err(e) => notify(ui, "!", &format!("PostgreSQL клиент: {e}")),
    }
}

// Встроенный файловый менеджер (cc-files): двухзонный, свои профили
// подключений в data/files. Пароли не уходят на диск; known_hosts —
// OpenSSH-формат, общий файл с ядром. Повторный вызов — фокус. Вызывается
// из тулбара WinSCP как фолбэк: внешний WinSCP не настроен — менеджер.
thread_local! {
    // Сильная ссылка на окно: без неё Slint закрывает окно при drop.
    static FILE_MANAGER: RefCell<Option<ccfiles::FileManager>> = const { RefCell::new(None) };
}

fn open_file_manager(ui: &CashControlWindow, ip: &str) {
    let existing = FILE_MANAGER.with(|m| m.borrow().is_some());
    if existing {
        FILE_MANAGER.with_borrow_mut(|f| {
            if let Some(f) = f {
                let _ = f.show();
            }
        });
        return;
    }
    let mut params = ccfiles::AppParams::new(crate::paths::data_dir().join("files"));
    // Демо-кассы в боевом приложении не нужны: только реальные профили.
    params.demo_profiles = false;
    // Активная касса: её содержимое — сразу справа. Пароль берём из
    // активной сессии; без подключения менеджер открывается локальным.
    if !ip.is_empty() {
        if let Some(password) = auth_password_for(ip) {
            let conn = APP.with(|c| c.borrow().as_ref().unwrap().cfg.connection.clone());
            params.bootstrap = Some(ccfiles::Bootstrap {
                host: ip.to_string(),
                port: conn.ssh_port,
                user: conn.ssh_login.clone(),
                password,
                zone: 1,
                // Сразу каталог кассового ПО, а не домашняя папка tc;
                // нет такого пути — менеджер сам откатится на home.
                start_dir: "/home/tc/storage/crystal-cash".into(),
            });
        } else {
            notify(ui, "i", &format!("{ip}: нет пароля сессии — открываю только этот ПК"));
        }
    }
    match ccfiles::FileManager::new(params) {
        Ok(fm) => {
            if let Err(e) = fm.show() {
                notify(ui, "!", &format!("Файлы: {e}"));
                return;
            }
            FILE_MANAGER.with(|m| *m.borrow_mut() = Some(fm));
            notify(ui, "+", "Файлы: менеджер открыт");
        }
        Err(e) => notify(ui, "!", &format!("Файлы: {e}")),
    }
}

// Окна терминала (cc-termui): по окну на IP; повторный вызов — фокус.
// Окно держит само себя (сильная ссылка утекает в open_terminal_window),
// поэтому в реестре достаточно слабых ссылок.
thread_local! {
    static TERMINALS: RefCell<HashMap<String, slint::Weak<cc_termui::TermWindow>>> =
        RefCell::new(HashMap::new());
}

fn open_terminal(ui: &CashControlWindow, ip: &str) {
    if let Some(w) = TERMINALS.with(|m| m.borrow().get(ip).cloned()) {
        if let Some(win) = w.upgrade() {
            win.show().ok();
            return;
        }
    }
    let (conn, passwords) = APP.with(|c| {
        let a = c.borrow();
        let a = a.as_ref().unwrap();
        (a.cfg.connection.clone(), a.passwords.clone())
    });
    let confirm_first_key = APP.with(|c| c.borrow().as_ref().unwrap().cfg.connection.ssh_confirm_first_key);
    let params = cc_termui::TermParams {
        host: ip.to_string(),
        ssh_port: conn.ssh_port,
        login: conn.ssh_login.clone(),
        passwords,
        known_hosts: paths::known_hosts_file(),
        confirm_first_key,
    };
    match cc_termui::open_terminal_window(params) {
        Ok(weak) => {
            TERMINALS.with(|m| m.borrow_mut().insert(ip.to_string(), weak));
            notify(ui, "+", &format!("Терминал: {ip}"));
        }
        Err(e) => notify(ui, "!", &format!("Терминал: {e}")),
    }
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
