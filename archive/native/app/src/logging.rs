
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const MAX_BYTES: u64 = 20 * 1024 * 1024;
const KEEP_DAYS: i64 = 30;

struct Logger {
    file: Mutex<Option<File>>,
    path: PathBuf,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warning,
    Error,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warning => "WARNING",
            Level::Error => "ERROR",
        }
    }
        pub fn parse(s: &str) -> Option<Level> {
        match s.trim() {
            "DEBUG" => Some(Level::Debug),
            "INFO" => Some(Level::Info),
            "WARNING" => Some(Level::Warning),
            "ERROR" => Some(Level::Error),
            _ => None,
        }
    }
}

pub fn logs_dir() -> PathBuf {
    crate::paths::app_root().join("logs")
}

pub fn init() {
    let dir = logs_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!(
        "app_{}_{}.log",
        chrono::Local::now().format("%Y%m%d"),
        std::process::id()
    ));
    prune_old(&dir);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();
    if LOGGER
        .set(Logger {
            file: Mutex::new(file),
            path,
        })
        .is_ok()
    {
        info("app", "Logger initialized");
    }
}

pub fn log(level: Level, module: &str, msg: &str) {
    let Some(l) = LOGGER.get() else { return };
    let line = format!(
        "{} | {:<8} | {} | {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        level.label(),
        module,
        msg
    );
    let mut guard = match l.file.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
        if let Ok(meta) = std::fs::metadata(&l.path) {
        if meta.len() > MAX_BYTES {
            let rotated = l.path.with_extension("log.1");
            *guard = None;
            let _ = std::fs::rename(&l.path, rotated);
            *guard = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&l.path)
                .ok();
        }
    }
    if let Some(f) = guard.as_mut() {
        let _ = f.write_all(line.as_bytes());
    }
        if level >= Level::Info {
        eprint!("{line}");
    }
}

pub fn info(module: &str, msg: &str) {
    log(Level::Info, module, msg);
}

pub fn warn(module: &str, msg: &str) {
    log(Level::Warning, module, msg);
}

pub fn error(module: &str, msg: &str) {
    log(Level::Error, module, msg);
}

#[allow(dead_code)]
pub fn audit(action_type: &str, action_name: &str, target: &str, result: &str, detail: &str) {
    let mut parts = vec![action_type.to_string(), action_name.to_string()];
    if !target.is_empty() {
        parts.push(format!("target={target}"));
    }
    if !result.is_empty() {
        parts.push(format!("result={result}"));
    }
    if !detail.is_empty() {
        parts.push(format!("detail={detail}"));
    }
    log(Level::Info, "AUDIT", &parts.join(" | "));
}

fn prune_old(dir: &Path) {
    let cutoff = chrono::Local::now() - chrono::Duration::days(KEEP_DAYS);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
                        let Some(rest) = name.strip_prefix("app_") else {
            continue;
        };
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let Ok(d) = chrono::NaiveDate::parse_from_str(&digits, "%Y%m%d") else {
            continue;
        };
        let file_dt = d.and_hms_opt(0, 0, 0).unwrap();
        let cutoff_naive = chrono::NaiveDateTime::new(cutoff.date_naive(), cutoff.time());
        if file_dt < cutoff_naive {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn list_files() -> Vec<PathBuf> {
    let dir = logs_dir();
    let mut out: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let n = p.file_name().map(|n| n.to_string_lossy().into_owned());
                    n.is_some_and(|n| n.starts_with("app_") && n.contains(".log"))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|p| std::cmp::Reverse(p.file_name().map(|n| n.to_string_lossy().into_owned())));
    out
}

pub fn read_tail(path: &Path, max_bytes: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max_bytes);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let raw = String::from_utf8_lossy(&buf);
    let trimmed = if start > 0 {
                match raw.find('\n') {
            Some(i) => &raw[i + 1..],
            None => "",
        }
    } else {
        raw.as_ref()
    };
    trimmed.replace('\r', "")
}
