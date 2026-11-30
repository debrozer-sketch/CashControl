//! Юнит-тесты psql read-half: guard, сборка команды, четыре исхода.
//! Эталоны строк — из tests/test_psql_collectors.py (байт-паритет).

use cc_info::psql::{
    build_read_command, clean_error, interpret, read_only_violation, BOTH_TRANSPORTS_NOTE,
    PSQL_NOT_FOUND_ERROR, PSQL_NOT_FOUND_MARKER, PSQL_SOCKET_MISS_MARKER, TCP_HOST,
};

const DRAWER_SQL: &str = "/home/tc/storage/drawer.sql";

fn shipped_command() -> String {
    build_read_command("retailOnlyDrawerClose").expect("shipped command")
}

// ── guard ─────────────────────────────────────────────────────────────

#[test]
fn shipped_command_passes_the_guard() {
    assert_eq!(read_only_violation(&shipped_command()), None);
}

#[test]
fn guard_catches_file_flag_variants() {
    for snippet in [
        format!(" -f {DRAWER_SQL}"),
        format!(" --file={DRAWER_SQL}"),
        " -f/tmp/x.sql".to_string(),
    ] {
        let broken = shipped_command() + &snippet;
        let violation = read_only_violation(&broken).expect("должен поймать");
        assert!(violation.contains("-f/--file"), "{snippet}: {violation}");
    }
}

#[test]
fn guard_catches_file_meta_and_write() {
    let base = shipped_command();
    let meta = base.clone() + r#" -c \"\i /home/tc/storage/drawer.sql\""#;
    let violation = read_only_violation(&meta).expect("\\i должен ловиться");
    assert!(violation.contains("\\i"));

    let write = base + " -c \"update sales_management_properties set property_value='false'\"";
    let violation = read_only_violation(&write).expect("write должен ловиться");
    assert!(violation.contains("записи в БД"));
}

#[test]
fn guard_catches_include_suffix_variants() {
    // Фикс дефекта исходника: \include ловится (было «nnclude»).
    for snippet in [r"\i x", r"\ir x", r"\include x", r"\INCLUDE x"] {
        let broken = format!("{} -c \"{}\"", shipped_command(), snippet);
        let violation =
            read_only_violation(&broken).unwrap_or_else(|| panic!("{snippet} прошёл guard"));
        assert!(violation.contains("\\i"));
    }
}

#[test]
fn guard_negative_cases_pass() {
    // -U, -t, -A — не флаги файла; \iron — не \i (следом буква).
    for ok in ["-U postgres", "-t -A", "x-file=y", r"\iron", "providers"] {
        let broken = format!("{} {}", shipped_command(), ok);
        assert_eq!(
            read_only_violation(&broken),
            None,
            "{ok} — ложное срабатывание"
        );
    }
}

#[test]
fn guard_message_names_the_reason() {
    let broken = shipped_command() + &format!(" -f {DRAWER_SQL}");
    let message = read_only_violation(&broken).expect("violation");
    assert!(message.contains(DRAWER_SQL), "не назван файл");
    assert!(message.contains("UPDATE"), "не сказано про запись");
    assert!(message.contains("_psql"), "не сказано, где объяснение");
}

#[test]
fn key_validation_rejects_injection() {
    assert!(build_read_command("retailOnlyDrawerClose'; update x set y='z").is_err());
    assert!(build_read_command("ключ с пробелом").is_err());
    assert!(build_read_command("").is_err());
    assert!(build_read_command("paymentTypeRanks").is_ok());
}

// ── сборка команды: сокет раньше TCP ──────────────────────────────────

#[test]
fn command_structure_socket_then_tcp() {
    let command = shipped_command();

    let before_marker = command.split(PSQL_SOCKET_MISS_MARKER).next().unwrap();
    assert!(!before_marker.contains(&format!("-h {TCP_HOST}")));
    assert!(before_marker.contains("OUT=$(\"$PSQL\" -U postgres -d catalog"));
    assert!(before_marker.contains("2>/dev/null); RC=$?"));

    let after_marker = command.split(PSQL_SOCKET_MISS_MARKER).nth(1).unwrap();
    assert!(after_marker.contains(&format!("-h {TCP_HOST}")));

    assert!(command.contains(&format!("echo \"{PSQL_SOCKET_MISS_MARKER}\" >&2")));
    assert!(command.contains("1>/dev/null; exit $?"));
    assert!(command.contains("printf '%s\\n' \"$OUT\""));
    assert!(command.contains("command -v psql"));
}

// ── четыре исхода ─────────────────────────────────────────────────────

#[test]
fn value_returned() {
    let (raw, error) = interpret(0, "[{\"a\":1}]", "", "paymentTypeRanks");
    assert_eq!(raw.as_deref(), Some("[{\"a\":1}]"));
    assert_eq!(error, None);
}

#[test]
fn missing_psql_distinct_from_missing_key() {
    let (raw, error) = interpret(
        127,
        "",
        &format!("sh: {PSQL_NOT_FOUND_MARKER}"),
        "retailOnlyDrawerClose",
    );
    assert_eq!(raw, None);
    assert_eq!(error.as_deref(), Some(PSQL_NOT_FOUND_ERROR));
    assert_ne!(error.as_deref(), Some("retailOnlyDrawerClose не найдена"));
}

#[test]
fn missing_key_names_the_key() {
    let (raw, error) = interpret(0, "", "", "paymentTypeRanks");
    assert_eq!(raw, None);
    assert_eq!(error.as_deref(), Some("paymentTypeRanks не найдена"));
}

#[test]
fn socket_miss_on_success_is_not_an_error() {
    let (raw, error) = interpret(0, "true", PSQL_SOCKET_MISS_MARKER, "retailOnlyDrawerClose");
    assert_eq!(raw.as_deref(), Some("true"));
    assert_eq!(error, None);
}

#[test]
fn failed_both_attempts_mention_both_transports() {
    let stderr = format!(
        "{PSQL_SOCKET_MISS_MARKER}\npsql: error: could not connect to server: No such file or directory"
    );
    let (raw, error) = interpret(2, "", &stderr, "retailOnlyDrawerClose");
    assert_eq!(raw, None);
    let error = error.expect("error");
    assert!(error.contains(BOTH_TRANSPORTS_NOTE));
    assert!(!error.contains(PSQL_SOCKET_MISS_MARKER));
    assert!(error.contains("could not connect"));
}

#[test]
fn single_attempt_failure_has_no_socket_note() {
    let (_, error) = interpret(2, "", "psql: error: password authentication failed", "k");
    let error = error.expect("error");
    assert!(!error.contains("проверены оба подключения"));
}

#[test]
fn clean_error_collapses_and_truncates() {
    let stderr = format!("{PSQL_NOT_FOUND_MARKER} {PSQL_SOCKET_MISS_MARKER}  a   b  ");
    assert_eq!(clean_error(&stderr, 2), "a b");
    assert_eq!(clean_error("", 3), "psql завершился с кодом 3");
    let long = "x".repeat(250);
    let cleaned = clean_error(&long, 1);
    assert_eq!(cleaned.chars().count(), 201);
    assert!(cleaned.ends_with('…'));
}

#[test]
fn markers_match_python_side() {
    // Паритет констант с Python-сторой (тест-двойник в pytest).
    assert_eq!(PSQL_NOT_FOUND_MARKER, "CASHCONTROL_PSQL_NOT_FOUND");
    assert_eq!(PSQL_SOCKET_MISS_MARKER, "CASHCONTROL_PSQL_SOCKET_MISS");
    assert_eq!(TCP_HOST, "127.0.0.1");
    assert_eq!(
        PSQL_NOT_FOUND_ERROR,
        "psql не найден на кассе: нет в PATH и в /usr/local/bin, /usr/bin, /usr/local/pgsql/bin, /opt/postgresql/*/bin. Проверка не выполнялась"
    );
    assert_eq!(
        BOTH_TRANSPORTS_NOTE,
        "проверены оба подключения: unix-сокет и 127.0.0.1"
    );
}
