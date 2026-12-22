
use cc_ssh::scp::{ScpHeader, ScpWire};

#[test]
fn sink_command_quotes_path_shlex_style() {
        assert_eq!(
        ScpWire::sink_command("/tmp/файл.txt", false).unwrap(),
        "scp -t '/tmp/файл.txt'"
    );
    assert_eq!(
        ScpWire::sink_command("/opt/file'x", true).unwrap(),
        "scp -p -t '/opt/file'\\''x'"
    );
}

#[test]
fn source_command_quotes_path() {
    assert_eq!(
        ScpWire::source_command("/a b/c", false).unwrap(),
        "scp -f '/a b/c'"
    );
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
    assert!(
        ScpHeader::parse("D0755 0 dir").is_err(),
        "D-строка — каталог, не файл"
    );
    assert!(ScpHeader::parse("garbage").is_err());
}

#[test]
fn header_accepts_cyrillic_name() {
    let h = ScpHeader::parse("C0644 100 имя.txt").expect("заголовок");
    assert_eq!(h.mode, 0o644);
    assert_eq!(h.size, 100);
    assert_eq!(h.name, "имя.txt");
    assert_eq!(
        ScpWire::put_command(h.mode, h.size, &h.name).unwrap(),
        "C0644 100 имя.txt"
    );
}

#[test]
fn header_accepts_padded_octal_mode() {
    let h = ScpHeader::parse("C00644 1 file").expect("заголовок");
    assert_eq!(h.mode, 0o644);
    assert_eq!(h.name, "file");
}

#[test]
fn ack_codes_follow_scp_semantics() {
    assert_eq!(ScpWire::ack_meaning(0x00), None);
    assert_eq!(ScpWire::ack_meaning(0x01), Some("warning".to_string()));
    assert_eq!(ScpWire::ack_meaning(0x02), Some("fatal".to_string()));
    assert_eq!(ScpWire::ack_meaning(0x43), Some("fatal".to_string()));
}

#[test]
fn scp_module_exported() {
    let _ = ScpWire::sink_command("x", false).unwrap();
    let _ = ScpHeader::parse("C0644 1 a").unwrap();
}
