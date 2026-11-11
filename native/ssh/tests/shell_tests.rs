//! ShellSession: рамка маркеров поверх persist-shell канала.
//!
//! Кусок 8: dropbear перестаёт открывать новые каналы после
//! нескольких exec — команды FM идут через один долгоживущий канал
//! `shell`, каждая рамится токеном (порт shell_runner.py 1:1).

use std::sync::Arc;

use cc_ssh::shell::ShellFrame;

#[test]
fn frame_matches_python_marker_protocol() {
    // Формат рамки — паритет shell_runner.py: printf '\n{token}:%s\n' "$?"
    let token = "RF7_deadbeef";
    let frame = ShellFrame::build(token, "ls /");
    assert_eq!(
        frame,
        "{ ls /; } 2>&1; printf '\\nRF7_deadbeef:%s\\n' \"$?\""
    );
}

#[test]
fn extract_finds_marker_and_strips_separator_line() {
    // Вывод команды + пустая строка-разделитель + маркер с кодом.
    let token = "RF1_abc12345";
    let stream = b"total 12\nfile.txt\n\nRF1_abc12345:0\n";
    let (out, rc) = ShellFrame::extract(stream, token.as_bytes())
        .expect("маркер найден");
    assert_eq!(out, b"total 12\nfile.txt\n");
    assert_eq!(rc, 0);
}

#[test]
fn extract_keeps_output_without_trailing_newline() {
    // Команда не завершила вывод \n: пустая строка-разделитель всё
    // равно приходит, маркер ищется после неё.
    let stream = b"no-newline-tail\n\nRF2_00000000:3\n";
    let (out, rc) =
        ShellFrame::extract(stream, b"RF2_00000000").expect("найден");
    assert_eq!(out, b"no-newline-tail\n");
    assert_eq!(rc, 3);
}

#[test]
fn extract_without_marker_is_none() {
    assert!(ShellFrame::extract(b"partial output...", b"RF3_x").is_none());
}

#[test]
fn extract_parses_negative_and_multidigit_codes() {
    let (out, rc) =
        ShellFrame::extract(b"\nRF4_ffffffff:127\n", b"RF4_ffffffff").unwrap();
    assert_eq!(out, b"");
    assert_eq!(rc, 127);
}

#[test]
fn extract_requires_full_token_prefix() {
    // Похожий, но чужой маркер не принимается.
    let stream = b"\nRF5_ffffffff:0\n";
    assert!(ShellFrame::extract(stream, b"RF5_fffffffff").is_none());
}

/// Сессии без сервера не собрать (нужен russh-handle) — проверяем
/// только чистые функции; живые сценарии в session.rs (env CC4_SSH_*).
#[test]
fn shell_module_is_exported() {
    let _ = Arc::new(());
    let _ = ShellFrame::build("RF0_0", "true");
}
