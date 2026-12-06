
use std::path::PathBuf;

pub const LOG_SOURCES: &[&str] = &[
    "/home/tc/storage/crystal-cash/logs",
    "/home/tc/storage/comproxy/logs",
    "/home/tc/storage/crystal-cash/modules/fiscalPrinter/templates",
    "/home/tc/storage/crystal-cash/config",
    "/home/tc/storage/status.txt",
];

pub const REMOTE_ARCHIVE: &str = "/home/tc/storage/logs-cash.tar.gz";
pub const REMOTE_SIZE_REPORT: &str = "/home/tc/storage/log_size.txt";
pub const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

fn joined_sources() -> String {
    LOG_SOURCES
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn count_files_command() -> String {
    format!("find {} 2>/dev/null | wc -l", joined_sources())
}

pub fn build_tar_command(verbose: bool) -> String {
    let v = if verbose { "v" } else { "" };
    format!(
        "rm -f '{REMOTE_ARCHIVE}'; tar -cz{v}f '{REMOTE_ARCHIVE}' {}",
        joined_sources()
    )
}

pub fn build_size_command() -> String {
    let dirs: Vec<&str> = LOG_SOURCES
        .iter()
        .copied()
        .filter(|s| !s.ends_with(".txt"))
        .collect();
    let mut parts = vec![
        format!("rm -f '{REMOTE_SIZE_REPORT}'"),
        format!(": > '{REMOTE_SIZE_REPORT}'"),
    ];
    for d in dirs {
        parts.push(format!("echo \"== {d}\" >> '{REMOTE_SIZE_REPORT}'"));
        parts.push(format!(
            "du -hs \"{d}\" >> '{REMOTE_SIZE_REPORT}' 2>/dev/null"
        ));
    }
    parts.join("; ")
}

pub fn timestamp_label() -> String {
    chrono::Local::now().format("%d_%m_%Y-%H_%M_%S").to_string()
}

pub fn archive_name(ip: &str) -> String {
    format!("logs-cash_{ip}_{}.tar.gz", timestamp_label())
}

pub fn dest_dir() -> PathBuf {
    crate::paths::data_dir().join("collected")
}

pub fn largest_source(report: &str) -> Option<(String, String)> {
    report
        .lines()
        .filter(|l| !l.starts_with("=="))
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let size = it.next()?.to_string();
            let path = it.next()?.to_string();
            Some((size, path))
        })
        .max_by_key(|(size, _)| size.clone())
}

pub fn human_size(num: f64) -> String {
    let units = ["Б", "КБ", "МБ", "ГБ", "ТБ"];
    let mut v = num;
    let mut u = 0;
    while v >= 1024.0 && u < units.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{} {}", num as u64, units[u])
    } else {
        format!("{v:.1} {}", units[u])
    }
}
