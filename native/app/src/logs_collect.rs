//! Сбор логов с кассы (паритет core/collect.py v3): упаковка tar на
//! кассе, скачивание архива по SCP, переименование с меткой времени.
//!
//! Упрощения против v3: без потокового прогресса по файлам (tar без
//! -v, этапы — уведомления) и без отчёта о размерах в окне статуса;
//! весь остальной контракт — тот же.

use std::path::PathBuf;

/// Что собираем — порядок как в v3 (паритет с ManageSet10).
pub const LOG_SOURCES: &[&str] = &[
    "/home/tc/storage/crystal-cash/logs",
    "/home/tc/storage/comproxy/logs",
    "/home/tc/storage/crystal-cash/modules/fiscalPrinter/templates",
    "/home/tc/storage/crystal-cash/config",
    "/home/tc/storage/status.txt",
];

pub const REMOTE_ARCHIVE: &str = "/home/tc/storage/logs-cash.tar.gz";
pub const REMOTE_SIZE_REPORT: &str = "/home/tc/storage/log_size.txt";
/// Потолок архива: дальше качать бессмысленно (место на кассе, время по SSH).
pub const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

fn joined_sources() -> String {
    LOG_SOURCES
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Сколько всего записей попадёт в архив (для процента; здесь — для отчёта).
pub fn count_files_command() -> String {
    format!("find {} 2>/dev/null | wc -l", joined_sources())
}

/// tar с полными путями: структура home/tc/storage/... сохраняется
/// (busybox tar на TinyCore --transform не понимает). Вербозный режим
/// печатает строку на объект — источник прогресса, как в v3.
pub fn build_tar_command(verbose: bool) -> String {
    let v = if verbose { "v" } else { "" };
    format!(
        "rm -f '{REMOTE_ARCHIVE}'; tar -cz{v}f '{REMOTE_ARCHIVE}' {}",
        joined_sources()
    )
}

/// du -hs по каталогам до упаковки (сжатый архив о разрастании не скажет).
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

/// ДД_ММ_ГГГГ-ЧЧ_ММ_СС, как в ManageSet10.
pub fn timestamp_label() -> String {
    chrono::Local::now().format("%d_%m_%Y-%H_%M_%S").to_string()
}

/// Локальное имя: logs-cash_<ip>_<метка>.tar.gz.
pub fn archive_name(ip: &str) -> String {
    format!("logs-cash_{ip}_{}.tar.gz", timestamp_label())
}

/// Каталог для архивов: data/collected (паритет default_dest_dir).
pub fn dest_dir() -> PathBuf {
    crate::paths::data_dir().join("collected")
}

/// Разбор строки du («1.5G /path») — для отчёта о самом большом каталоге.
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
