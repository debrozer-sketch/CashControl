//! Спайк-стенд: окно терминала из cc-termui, параметры — переменные
//! окружения TERMUI_HOST, TERMUI_PORT (22), TERMUI_LOGIN (tc), TERMUI_PASS.

use std::path::PathBuf;

use cc_termui::{open_terminal_window, TermParams};

fn main() {
    let params = TermParams {
        host: std::env::var("TERMUI_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
        ssh_port: std::env::var("TERMUI_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(22),
        login: std::env::var("TERMUI_LOGIN").unwrap_or_else(|_| "tc".into()),
        passwords: vec![std::env::var("TERMUI_PASS").unwrap_or_default()],
        known_hosts: std::env::current_dir()
            .map(|d| d.join("termui_known_hosts"))
            .unwrap_or_else(|_| PathBuf::from("termui_known_hosts")),
    };
    if let Err(e) = open_terminal_window(params) {
        eprintln!("терминал: {e}");
        return;
    }
    slint::run_event_loop().expect("event loop");
}
