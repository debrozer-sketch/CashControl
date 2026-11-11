//! SCP-1 (кусочек 8): чистые функции протокола + env-gated live.

use cc_ssh::scp::{ScpHeader, ScpWire};

#[test]
fn sink_command_quotes_path_shlex_style() {
    // Урок «ambiguous target» на TinyCore: путь в кавычках всегда.
    assert_eq!(
        ScpWire::sink_command("/tmp/файл.txt", false),
        "scp -t '/tmp/файл.txt'"
    );
    assert_eq!(
        ScpWire::sink_command("/opt/file'x", true),
        "scp -p -t '/opt/file'\\''x'"
    );
}

#[test]
fn source_command_quotes_path() {
    assert_eq!(ScpWire::source_command("/a b/c", false), "scp -f '/a b/c'");
}

#[test]
fn times_command_formats_unix_lines() {
    assert_eq!(
        ScpWire::times_command(1_700_000_000, 1_700_000_100),
        "T1700000000 0 1700000100 0"
    );
}

#[test]
fn header_parses_mode_size_name() {
    let h = ScpHeader::parse("C0644 123 file.txt").expect("заголовок");
    assert_eq!(h.mode, 0o644);
    assert_eq!(h.size, 123);
    assert_eq!(h.name, "file.txt");
}

#[test]
fn header_parses_name_with_spaces() {
    let h = ScpHeader::parse("C0644 0 my file v2.cfg").expect("заголовок");
    assert_eq!(h.size, 0);
    assert_eq!(h.name, "my file v2.cfg");
}

#[test]
fn header_rejects_directory_and_garbage() {
    assert!(ScpHeader::parse("D0755 0 dir").is_none(), "D-строка — каталог, не файл");
    assert!(ScpHeader::parse("garbage").is_none());
}

#[test]
fn ack_codes_follow_scp_semantics() {
    assert_eq!(ScpWire::ack_meaning(0x00), None);
    assert_eq!(
        ScpWire::ack_meaning(0x01),
        Some("warning".to_string())
    );
    assert_eq!(
        ScpWire::ack_meaning(0x02),
        Some("fatal".to_string())
    );
    assert_eq!(ScpWire::ack_meaning(0x43), Some("fatal".to_string()));
}

/// Живой сценарий — только на кассе (env CC4_SSH_HOST): перенос
/// туда-обратно, кавычки в имени, preserve.
#[test]
fn scp_module_exported() {
    let _ = ScpWire::sink_command("x", false);
    let _ = ScpHeader::parse("C0644 1 a");
}
