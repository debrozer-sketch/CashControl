//! Общее хранилище данных: единый поиск корневой data/ и потокобезопасный hosts.json.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fs2::FileExt;

/// Лимит записей hosts.json — единый для всех процессов.
pub const HOSTS_LIMIT: usize = 50;

const LOCK_RETRY: Duration = Duration::from_millis(25);
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

/// Канонический поиск корневого каталога данных:
/// каталог exe → родитель bin/ → `<root>/data` (создаётся), fallback `<cwd>/data`.
pub fn resolve_data_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let root = if dir.file_name().and_then(|s| s.to_str()) == Some("bin") {
                dir.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| dir.to_path_buf())
            } else {
                dir.to_path_buf()
            };
            let d = root.join("data");
            let _ = std::fs::create_dir_all(&d);
            return d;
        }
    }
    let d = PathBuf::from("data");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn lock_hosts(path: &Path) -> Result<(std::fs::File, PathBuf), std::io::Error> {
    let lock_path = path.with_file_name("hosts.json.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)?;
    let deadline = Instant::now() + LOCK_TIMEOUT;
    loop {
        match file.lock_exclusive() {
            Ok(_) => return Ok((file, lock_path)),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        format!("hosts.json lock timeout: {}", lock_path.display()),
                    ));
                }
                std::thread::sleep(LOCK_RETRY);
            }
            Err(e) => return Err(e),
        }
    }
}

fn read_hosts_unlocked(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<serde_json::Value>>(&s).ok())
        .unwrap_or_default()
}

fn write_hosts_atomic(path: &Path, list: &[serde_json::Value]) -> Result<(), std::io::Error> {
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(serde_json::to_string_pretty(list).unwrap_or_else(|_| "[]".into()).as_bytes())?;
        f.sync_all()?;
    }
    // rename поверх существующего файла на Windows требует удаления цели.
    if path.is_file() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&tmp, path)
}

/// Миграция legacy `db_hosts.json` → `hosts.json` (port/login → db_port/db_login).
pub fn migrate_legacy_hosts(path: &Path) {
    if std::fs::exists(path).unwrap_or(false) {
        return;
    }
    let legacy = path.with_file_name("db_hosts.json");
    let Ok(txt) = std::fs::read_to_string(&legacy) else { return };
    let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&txt) else { return };
    let converted: Vec<serde_json::Value> = arr
        .iter()
        .map(|x| {
            let mut obj = x.as_object().cloned().unwrap_or_default();
            if let Some(p) = obj.remove("port") {
                obj.entry("db_port".to_string()).or_insert(p);
            }
            if let Some(l) = obj.remove("login") {
                obj.entry("db_login".to_string()).or_insert(l);
            }
            serde_json::Value::Object(obj)
        })
        .collect();
    if let Ok(out) = serde_json::to_string_pretty(&converted) {
        let _ = std::fs::write(path, out);
    }
}

/// Список IP из hosts.json (порядок файла, без дублей).
pub fn load_host_ips(path: &Path) -> Vec<String> {
    migrate_legacy_hosts(path);
    let mut out: Vec<String> = Vec::new();
    for v in read_hosts_unlocked(path) {
        if let Some(ip) = v.get("ip").and_then(|s| s.as_str()) {
            if !out.iter().any(|x| x == ip) {
                out.push(ip.to_string());
            }
        }
    }
    out
}

/// Добавляет/обновляет хост под файловой блокировкой (retry + таймаут):
/// перед записью файл перечитывается с диска и сливается с новой записью,
/// поэтому параллельные записи из разных процессов не затирают друг друга.
/// `extra` — дополнительные поля (например db_port/db_login), перекрывающие старые значения.
pub fn upsert_host(
    path: &Path,
    ip: &str,
    extra: Option<&serde_json::Value>,
) -> Result<(), std::io::Error> {
    let ip = ip.trim();
    if ip.is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    migrate_legacy_hosts(path);
    let (lock, _lock_path) = lock_hosts(path)?;
    let mut list = read_hosts_unlocked(path);
    let existing = list
        .iter()
        .find(|x| x.get("ip").and_then(|v| v.as_str()) == Some(ip))
        .cloned();
    list.retain(|x| x.get("ip").and_then(|v| v.as_str()) != Some(ip));

    let mut entry = match existing {
        Some(serde_json::Value::Object(obj)) => obj,
        _ => serde_json::Map::new(),
    };
    entry.insert("ip".to_string(), serde_json::Value::String(ip.to_string()));
    if let Some(serde_json::Value::Object(extra_obj)) = extra {
        for (k, v) in extra_obj {
            entry.insert(k.clone(), v.clone());
        }
    }
    list.insert(0, serde_json::Value::Object(entry));
    list.truncate(HOSTS_LIMIT);
    let res = write_hosts_atomic(path, &list);
    let _ = lock.unlock();
    drop(lock);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("cc4_ds_{tag}_{}", std::process::id()))
    }

    #[test]
    fn upsert_replaces_and_moves_to_front() {
        let dir = temp_path("upsert");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hosts.json");
        upsert_host(&path, "10.0.0.1", None).unwrap();
        upsert_host(&path, "10.0.0.2", None).unwrap();
        upsert_host(&path, "10.0.0.1", Some(&serde_json::json!({"db_port": 5432}))).unwrap();
        let ips = load_host_ips(&path);
        assert_eq!(ips, vec!["10.0.0.1", "10.0.0.2"]);
        let raw = read_hosts_unlocked(&path);
        assert_eq!(raw[0]["db_port"], 5432);
        assert_eq!(raw[1].as_object().unwrap().get("db_port"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn limit_is_enforced() {
        let dir = temp_path("limit");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hosts.json");
        for i in 0..60 {
            upsert_host(&path, &format!("10.1.0.{i}"), None).unwrap();
        }
        assert_eq!(load_host_ips(&path).len(), HOSTS_LIMIT);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_writers_do_not_lose_entries() {
        let dir = temp_path("conc");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hosts.json");
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let p = path.clone();
                std::thread::spawn(move || {
                    for i in 0..5 {
                        upsert_host(&p, &format!("10.{t}.{i}.7"), None).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let ips = load_host_ips(&path);
        assert_eq!(ips.len(), 8 * 5, "каждая запись должна выжить: {ips:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
