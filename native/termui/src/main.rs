#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use cc_termui::{open_terminal_window, TermParams};

fn resolve_data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("TERMUI_DATA_DIR") {
        if !d.trim().is_empty() {
            let p = PathBuf::from(d);
            let _ = std::fs::create_dir_all(&p);
            return p;
        }
    }
    cc_core::data_store::resolve_data_dir()
}

fn main() {
    let data_dir = resolve_data_dir();

    let (mut cfg_login, mut cfg_port, passwords) = load_fallback_ssh_cfg(&data_dir);
    if let Ok(l) = std::env::var("TERMUI_LOGIN") {
        if !l.trim().is_empty() {
            cfg_login = l;
        }
    }
    if let Ok(p) = std::env::var("TERMUI_PORT") {
        if let Ok(n) = p.trim().parse() {
            cfg_port = n;
        }
    }

    let known_hosts = std::env::var("TERMUI_KNOWN_HOSTS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("known_hosts"));

    let params = TermParams {
        host: std::env::var("TERMUI_HOST").unwrap_or_default(),
        ssh_port: cfg_port,
        login: cfg_login,
        passwords,
        known_hosts,
        confirm_first_key: false,
        theme: std::env::var("TERMUI_THEME").unwrap_or_else(|_| "light".into()),
    };
    if let Err(e) = open_terminal_window(params) {
        eprintln!("терминал: {e}");
        return;
    }
    slint::run_event_loop().expect("event loop");
}

fn load_fallback_ssh_cfg(data_dir: &std::path::Path) -> (String, u16, Vec<String>) {
    let settings_path = data_dir.join("settings.json");
    let raw_json = std::fs::read_to_string(settings_path).unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&raw_json).unwrap_or_default();
    let conn = &v["connection"];
    let login = conn["ssh_login"].as_str().unwrap_or("tc").to_string();
    let port = conn["ssh_port"].as_u64().unwrap_or(22) as u16;

    let passwords = cc_crypto::keystore::decrypt_passwords_field(data_dir, "ssh_passwords_encrypted")
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    (login, port, passwords)
}
