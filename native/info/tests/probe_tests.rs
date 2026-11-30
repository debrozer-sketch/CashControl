//! Юнит-тесты probe: скрипт покрывает все ветки, парсинг устойчив.

use cc_info::probe::{parse, Probe};
use cc_info::script;

#[test]
fn script_covers_all_detection_branches() {
    let s = script();
    assert!(s.contains("uname -r"));
    assert!(s.contains("uname -m"));
    assert!(s.contains("hostname"));
    assert!(s.contains("tinycore")); // kernel-ветка + ветка case
    assert!(s.contains("/etc/sysconfig/tcedir"));
    assert!(s.contains("/etc/lsb-release"));
    assert!(s.contains("/usr/share/doc/tc/release.txt"));
    assert!(s.contains("DISTRIB_RELEASE"));
    assert!(s.contains("PRETTY_NAME"));
    assert!(s.contains("/proc/cpuinfo"));
    assert!(s.contains("nproc"));
    // Гарантия exit 0: последняя строка — echo-блок.
    assert!(s.trim_end().ends_with(r#"echo "CPU_CORES=$CORES""#));
}

#[test]
fn parse_full_output() {
    let probe = parse(
        "KERNEL=4.14.10-tinycore\n\
         ARCHITECTURE=i686\n\
         HOSTNAME=register-01\n\
         OS_TYPE=tinycore\n\
         OS_VERSION=10.1\n\
         CPU_MODEL=Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz\n\
         CPU_CORES=4\n",
    );
    assert_eq!(probe.kernel.as_deref(), Some("4.14.10-tinycore"));
    assert_eq!(probe.architecture.as_deref(), Some("i686"));
    assert_eq!(probe.hostname.as_deref(), Some("register-01"));
    assert_eq!(probe.os_type.as_deref(), Some("tinycore"));
    assert_eq!(probe.os_version.as_deref(), Some("10.1"));
    assert_eq!(
        probe.cpu_model.as_deref(),
        Some("Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz")
    );
    assert_eq!(probe.cpu_cores.as_deref(), Some("4"));
}

#[test]
fn parse_splits_on_first_equals_only() {
    // Значения содержат '=' и пробелы (PRETTY_NAME без кавычек).
    let probe = parse("OS_VERSION=Ubuntu 22.04.5 LTS\nKERNEL=5.15.0-1=custom\n");
    assert_eq!(probe.os_version.as_deref(), Some("Ubuntu 22.04.5 LTS"));
    assert_eq!(probe.kernel.as_deref(), Some("5.15.0-1=custom"));
}

#[test]
fn parse_empty_value_is_none() {
    let probe = parse("CPU_MODEL=\nCPU_CORES=\nOS_TYPE=tinycore\n");
    assert_eq!(probe.cpu_model, None);
    assert_eq!(probe.cpu_cores, None);
    assert_eq!(probe.os_type.as_deref(), Some("tinycore"));
}

#[test]
fn parse_ignores_unknown_lines_and_noise() {
    // stderr-мусор, версии, пустые строки — не поля.
    let probe = parse("Linux version 4.14\n\ngcc 7.2.0\nFOO=bar\nKERNEL=1.2.3\n");
    assert_eq!(probe.kernel.as_deref(), Some("1.2.3"));
    assert_eq!(probe.os_type, None);
    assert_eq!(probe.cpu_model, None);
}

#[test]
fn parse_empty_stdout_gives_all_none() {
    assert_eq!(parse(""), Probe::default());
}
