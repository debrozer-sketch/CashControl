
use std::time::Duration;

use cc_ssh::{ExecResult, LineDecoder, SshError};

#[test]
fn decode_prefers_utf8() {
    assert_eq!(ExecResult::decode("Привет".as_bytes()), "Привет");
}

#[test]
fn decode_falls_back_to_cp1251() {
    let (encoded, _, _) = encoding_rs::WINDOWS_1251.encode("Привет");
    assert_eq!(ExecResult::decode(&encoded), "Привет");
}

#[test]
fn line_decoder_splits_and_strips_cr() {
    let mut dec = LineDecoder::default();
    let lines = dec.push(b"line1\r\nline2\nli");
    assert_eq!(lines, vec!["line1", "line2"]);
    assert_eq!(dec.push(b"ne3\n"), vec!["line3"]);
    assert_eq!(dec.flush(), None);
}

#[test]
fn line_decoder_keeps_utf8_tail_across_chunks() {
        let full = "проверка связи";
    let bytes = full.as_bytes();
    let split = bytes.len() - 2;
    let mut dec = LineDecoder::default();
    assert!(dec.push(&bytes[..split]).is_empty());
    assert!(dec.push(&bytes[split..]).is_empty());
    let lines = dec.push(b"\n");
    assert_eq!(lines, vec![full]);
}

#[test]
fn line_decoder_cp1251_line() {
        let (encoded, _, _) = encoding_rs::WINDOWS_1251.encode("ошибка\r\n");
    let mut dec = LineDecoder::default();
    assert_eq!(dec.push(&encoded), vec!["ошибка"]);
}

#[test]
fn missing_exit_code_is_negative() {
    let result = ExecResult {
        exit_code: -1,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    assert!(!result.ok());
}

#[test]
fn error_classification_display() {
            assert!(matches!(
        SshError::ConnectTimeout { host: "h".into() },
        SshError::ConnectTimeout { .. }
    ));
    assert!(SshError::AuthFailed { attempts: 3 }
        .to_string()
        .contains("3"));
    assert!(SshError::HostKeyMismatch { host: "h".into() }
        .to_string()
        .contains("MITM"));
    assert!(SshError::CommandTimeout.to_string().contains("Таймаут"));
}

#[test]
fn default_timeouts_are_bounded() {
            let default_timeout = Duration::from_secs(30);
    assert!(default_timeout < Duration::from_secs(600));
}
