// Не показывать консоль в release-сборке под Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod collect;
mod config;
mod keystore;
mod paths;
mod registry;
mod session;
mod sessions;

use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

slint::include_modules!();

fn tab(ip: &str, status: &str) -> CashTab {
    CashTab { ip: ip.into(), status: status.into() }
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = CashControlWindow::new()?;

    // ── вкладки ────────────────────────────────────────────────────────
    let tabs: Rc<VecModel<CashTab>> = Rc::new(VecModel::from(vec![
        tab("172.18.105.97", "ok"),
        tab("192.168.66.9", "ok"),
    ]));
    ui.set_tabs(ModelRc::from(tabs.clone()));

    ui.on_add_tab_requested({
        let tabs = tabs.clone();
        let weak = ui.as_weak();
        move |ip: SharedString| {
            tabs.push(tab(ip.trim(), "unknown"));
            if let Some(ui) = weak.upgrade() {
                ui.set_active_index(tabs.row_count() as i32 - 1);
            }
        }
    });

    ui.on_close_tab_requested({
        let tabs = tabs.clone();
        let weak = ui.as_weak();
        move |i: i32| {
            if tabs.row_count() <= 1 || i < 0 {
                return;
            }
            tabs.remove(i as usize);
            if let Some(ui) = weak.upgrade() {
                let last = tabs.row_count() as i32 - 1;
                let active = ui.get_active_index();
                // закрыли вкладку левее активной — активная сдвинулась влево;
                // закрыли активную — выбираем соседнюю
                let next = if i < active { active - 1 } else { active };
                ui.set_active_index(next.clamp(0, last));
            }
        }
    });

    ui.on_rename_tab_requested({
        let tabs = tabs.clone();
        move |i: i32, ip: SharedString| {
            if let Some(mut t) = tabs.row_data(i as usize) {
                t.ip = ip.trim().into();
                tabs.set_row_data(i as usize, t);
            }
        }
    });

    ui.on_tab_selected(|i| println!("tab selected: {i}"));

    // ── действия: тулбар, сайдбар, VNC-панель, горячие клавиши ──────────
    ui.on_action({
        let weak = ui.as_weak();
        move |id: SharedString| {
            let Some(ui) = weak.upgrade() else { return };
            match id.as_str() {
                // Демо VNC-конечного автомата; подставьте реальный клиент.
                "vnc-connect" => ui.set_vnc_state("connected".into()),
                "vnc-disconnect" => ui.set_vnc_state("idle".into()),
                other => println!("action: {other}"),
            }
        }
    });

    ui.on_open_link(|v| println!("open link: {v}"));
    ui.on_vnc_click(|x, y| println!("vnc click: {x:.0},{y:.0}"));

    ui.run()
}
