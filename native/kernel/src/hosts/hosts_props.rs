use proptest::prelude::*;

use super::{
    decide, foreign_lines, host_expr, merge_record, parse_entries, render_file, HostKeyDecision,
    HostKeyEntry,
};

const KEY_A: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFirst";
const KEY_B: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAISecond";

fn entry(host: &str, key: &str) -> HostKeyEntry {
    HostKeyEntry {
        host: host.to_string(),
        key: key.to_string(),
    }
}

proptest! {
    #[test]
    fn prop_parse_never_panics(text in any::<String>()) {
        let entries = parse_entries(&text);
        let _ = foreign_lines(&text);
        let _ = render_file(&entries, &foreign_lines(&text));
    }

    #[test]
    fn prop_record_then_decide_trusted(
        host in "[a-zA-Z0-9.-]{1,20}",
        port in any::<u16>(),
        key in "[a-z0-9-]{1,10} [A-Za-z0-9+/=]{1,20}",
    ) {
        let entries = Vec::new();
        let recorded = merge_record(&entries, &host, port, &key).expect("must add");
        prop_assert_eq!(decide(&recorded, &host, port, &key), HostKeyDecision::Trusted);
        prop_assert!(super::has_entry(&recorded, &host, port));
        let text = render_file(&recorded, &[]);
        let parsed = parse_entries(&text);
        prop_assert_eq!(decide(&parsed, &host, port, &key), HostKeyDecision::Trusted);
        prop_assert!(merge_record(&parsed, &host, port, &key).is_none());
    }
}

#[test]
fn regress_host_expr_ports() {
    assert_eq!(host_expr("10.0.0.5", 22), "10.0.0.5");
    assert_eq!(host_expr("10.0.0.5", 2222), "[10.0.0.5]:2222");
}

#[test]
fn regress_parse_ignores_foreign_and_malformed() {
    let text = "\n# comment\n|1|hashed= ssh-ed25519 AAAA\nbadline\n  10.0.0.9 ssh-rsa AAAAother  \r\n";
    assert_eq!(
        parse_entries(text),
        vec![entry("10.0.0.9", "ssh-rsa AAAAother")]
    );
    assert_eq!(
        foreign_lines(text),
        vec!["# comment".to_string(), "|1|hashed= ssh-ed25519 AAAA".to_string()]
    );
}

#[test]
fn regress_decide_flow_and_rotation() {
    let entries = Vec::new();
    assert_eq!(decide(&entries, "10.0.0.5", 22, KEY_A), HostKeyDecision::FirstUse);
    let added = merge_record(&entries, "10.0.0.5", 22, KEY_A).unwrap();
    assert_eq!(decide(&added, "10.0.0.5", 22, KEY_A), HostKeyDecision::Trusted);
    assert_eq!(decide(&added, "10.0.0.5", 22, KEY_B), HostKeyDecision::Mismatch);
    assert_eq!(decide(&added, "10.0.0.5", 2222, KEY_A), HostKeyDecision::FirstUse);

    let rotated = merge_record(&added, "10.0.0.5", 22, KEY_B).unwrap();
    assert_eq!(rotated.len(), 1);
    assert_eq!(decide(&rotated, "10.0.0.5", 22, KEY_B), HostKeyDecision::Trusted);
}

#[test]
fn regress_merge_preserves_other_hosts_and_dedups_target() {
    let entries = vec![
        entry("10.0.0.9", KEY_A),
        entry("10.0.0.5", KEY_A),
        entry("10.0.0.5", KEY_A),
        entry("10.0.0.6", KEY_B),
    ];
    assert!(merge_record(&entries, "10.0.0.5", 22, KEY_A).is_none());
    let merged = merge_record(&entries, "10.0.0.5", 22, KEY_B).unwrap();
    assert_eq!(
        merged,
        vec![
            entry("10.0.0.9", KEY_A),
            entry("10.0.0.5", KEY_B),
            entry("10.0.0.6", KEY_B),
        ]
    );
}

#[test]
fn regress_forget_and_render_order() {
    let entries = vec![
        entry("10.0.0.5", KEY_A),
        entry("10.0.0.9", KEY_B),
        entry("10.0.0.5", KEY_B),
    ];
    let (kept, removed) = super::forget_entries(&entries, "10.0.0.5", 22);
    assert_eq!(removed, 2);
    assert_eq!(kept, vec![entry("10.0.0.9", KEY_B)]);
    let text = render_file(&kept, &["# comment".to_string(), "|1|hash key".to_string()]);
    assert_eq!(text, "10.0.0.9 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAISecond\n# comment\n|1|hash key\n");
}
