//! Точка входа отдельного процесса терминала cc-termui.
//! Параметры передаются через переменные окружения:
//! TERMUI_HOST, TERMUI_PORT (22), TERMUI_LOGIN (tc),
//! TERMUI_PASS / TERMUI_PASSWORDS_JSON, TERMUI_KNOWN_HOSTS.

use std::path::PathBuf;

use cc_termui::{open_terminal_window, TermParams};

fn main() {
    let passwords: Vec<String> = std::env::var("TERMUI_PASSWORDS_JSON")
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| vec![std::env::var("TERMUI_PASS").unwrap_or_default()]);

    let known_hosts = std::env::var("TERMUI_KNOWN_HOSTS")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::current_dir()
                .map(|d| d.join("termui_known_hosts"))
                .unwrap_or_else(|_| PathBuf::from("termui_known_hosts"))
        });

    let params = TermParams {
        host: std::env::var("TERMUI_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
        ssh_port: std::env::var("TERMUI_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(22),
        login: std::env::var("TERMUI_LOGIN").unwrap_or_else(|_| "tc".into()),
        passwords,
        known_hosts,
        confirm_first_key: false,
        theme: std::env::var("TERMUI_THEME").unwrap_or_else(|_| "vice-dark".into()),
    };
    if let Err(e) = open_terminal_window(params) {
        eprintln!("терминал: {e}");
        return;
    }
    slint::run_event_loop().expect("event loop");
}
