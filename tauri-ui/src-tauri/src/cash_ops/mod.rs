use std::collections::HashMap;
use std::path::Path;

pub mod collectors;
pub mod commands;
pub mod launcher;
pub mod settings;
pub mod ssh_pool;

pub use collectors::*;
pub use commands::*;
pub use launcher::*;
pub use settings::*;
pub use ssh_pool::*;
use serde::{Deserialize, Serialize};

pub fn atomic_write_file(target: &Path, content: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Создание каталога: {e}"))?;
    }
    let pid = std::process::id();
    let tmp = target.with_extension(format!("tmp.{pid}"));
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("Запись временного файла: {e}"))?;
        f.write_all(content)
            .map_err(|e| format!("Запись данных: {e}"))?;
        let _ = f.sync_all();
    }
    if target.is_file() {
        let bak = target.with_extension("json.bak");
        let _ = std::fs::copy(target, &bak);
    }
    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Атомарная замена файла {}: {e}", target.display()));
    }
    Ok(())
}

fn read_settings_root_safe(data_dir: &Path) -> (serde_json::Value, Option<String>) {
    let settings_path = data_dir.join("settings.json");
    if !settings_path.is_file() {
        return (serde_json::json!({}), None);
    }
    let raw = match std::fs::read_to_string(&settings_path) {
        Ok(r) => r,
        Err(e) => {
            let msg = format!("Не удалось прочитать settings.json: {e}");
            append_app_log(data_dir, "app", "ERROR", &msg);
            return (serde_json::json!({}), Some(msg));
        }
    };
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
        if val.is_object() {
            return (val, None);
        }
    }

    let ts = timestamp_label_utc();
    let corrupt_path = data_dir.join(format!("settings.json.corrupt.{ts}"));
    let _ = std::fs::copy(&settings_path, &corrupt_path);

    let bak_path = data_dir.join("settings.json.bak");
    if let Ok(bak_raw) = std::fs::read_to_string(&bak_path) {
        if let Ok(bak_val) = serde_json::from_str::<serde_json::Value>(&bak_raw) {
            if bak_val.is_object() {
                let _ = atomic_write_file(&settings_path, bak_raw.as_bytes());
                let msg = format!(
                    "settings.json был повреждён и восстановлен из резервной копии (битый файл: {})",
                    corrupt_path.file_name().and_then(|n| n.to_str()).unwrap_or("corrupt")
                );
                append_app_log(data_dir, "app", "WARNING", &msg);
                return (bak_val, Some(msg));
            }
        }
    }

    let msg = format!(
        "settings.json повреждён (сохранена копия {}), используются настройки по умолчанию",
        corrupt_path.file_name().and_then(|n| n.to_str()).unwrap_or("corrupt")
    );
    append_app_log(data_dir, "app", "ERROR", &msg);
    (serde_json::json!({}), Some(msg))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SettingsFile {
    connection: ConnCfg,
}

#[derive(Deserialize)]
#[serde(default)]
pub(crate) struct ConnCfg {
    ssh_login: String,
    ssh_passwords_encrypted: Vec<String>,
    ssh_port: u16,
    db_login: String,
    db_passwords_encrypted: Vec<String>,
    db_port: u16,
    timeout: f64,
    connect_timeout: f64,
}

impl Default for ConnCfg {
    fn default() -> Self {
        Self {
            ssh_login: if cfg!(feature = "public") {
                String::new()
            } else {
                "tc".to_string()
            },
            ssh_passwords_encrypted: Vec::new(),
            ssh_port: 22,
            db_login: "postgres".to_string(),
            db_passwords_encrypted: Vec::new(),
            db_port: 5432,
            timeout: 15.0,
            connect_timeout: 5.0,
        }
    }
}

#[derive(Serialize)]
pub struct UiRowDto {
    pub k: String,
    pub v: String,
    pub cls: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix_confirm: Option<bool>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct AliasesFile {
    version: u32,
    aliases: HashMap<String, String>,
}

pub fn aliases_list(data_dir: &Path) -> HashMap<String, String> {
    let path = data_dir.join("aliases.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<AliasesFile>(&s).ok())
        .map(|f| f.aliases)
        .unwrap_or_default()
}

pub fn alias_set(data_dir: &Path, key: &str, name: &str) -> Result<(), String> {
    let clean_key = key.trim();
    let clean_name = name.trim();
    if clean_key.is_empty() || clean_name.is_empty() {
        return Err("Ключ и название алиаса не могут быть пустыми".into());
    }
    let mut map = aliases_list(data_dir);
    map.insert(clean_key.to_string(), clean_name.to_string());
    let body = serde_json::to_string_pretty(&AliasesFile { version: 1, aliases: map })
        .map_err(|e| e.to_string())?;
    atomic_write_file(&data_dir.join("aliases.json"), body.as_bytes())
}

pub fn alias_delete(data_dir: &Path, key: &str) -> Result<(), String> {
    let mut map = aliases_list(data_dir);
    if map.remove(key.trim()).is_some() {
        let body = serde_json::to_string_pretty(&AliasesFile { version: 1, aliases: map })
            .map_err(|e| e.to_string())?;
        atomic_write_file(&data_dir.join("aliases.json"), body.as_bytes())?;
    }
    Ok(())
}

#[derive(Serialize)]
pub struct UiSectionDto {
    pub title: String,
    pub rows: Vec<UiRowDto>,
}

#[derive(Serialize)]
pub struct CashInfoResponse {
    pub online: bool,
    pub status_text: String,
    pub sections: Vec<UiSectionDto>,
}

#[derive(Serialize)]
pub struct SshSettingsDto {
    pub ssh_login: String,
    pub ssh_port: u16,
    pub ssh_passwords: Vec<String>,
    pub data_dir: String,
}

#[cfg(not(feature = "public"))]
#[path = "internal_native.rs"]
pub mod internal_native;

fn timestamp_label_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;
    let ss = sod % 60;
        let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    format!("{d:02}_{m:02}_{y:04}-{hh:02}_{mm:02}_{ss:02}")
}
fn date_ymd_utc() -> (i64, i64, i64, i64, i64, i64) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;
    let ss = sod % 60;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y, m, d, hh, mm, ss)
}

pub fn append_app_log(data_dir: &Path, kind: &str, level: &str, msg: &str) {
    use std::io::Write;
    let dir = data_dir.join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let (y, m, d, hh, mm, ss) = date_ymd_utc();
    let prefix = if kind == "audit" { "audit" } else { "cashcontrol" };
    let file = dir.join(format!("{prefix}_{y:04}-{m:02}-{d:02}.log"));
    let lvl = match level.to_ascii_uppercase().as_str() {
        "WARN" | "WARNING" => "WARNING",
        "ERR" | "ERROR" | "CRITICAL" => "ERROR",
        "DEBUG" => "DEBUG",
        _ => "INFO",
    };
    let clean_msg = msg.replace('\r', " ").replace('\n', " ");
    let line = format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02} | {lvl} | {clean_msg}\n");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn app_logs_list(data_dir: &Path, kind: &str) -> Vec<String> {
    let dir = data_dir.join("logs");
    let prefix = if kind == "audit" { "audit_" } else { "cashcontrol_" };
    let mut files = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with(prefix) && name.ends_with(".log") {
                        files.push(name.to_string());
                    }
                }
            }
        }
    }
    files.sort();
    files.reverse();
    files
}

pub fn app_logs_read(data_dir: &Path, file_name: &str) -> Result<String, String> {
    if file_name.is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains("..")
    {
        return Err("Некорректное имя файла лога".into());
    }
    let path = data_dir.join("logs").join(file_name);
    let data = std::fs::read(&path).map_err(|e| format!("Чтение лога: {e}"))?;
    const MAX_BYTES: usize = 2 * 1024 * 1024;
    if data.len() > MAX_BYTES {
        let tail = &data[data.len() - MAX_BYTES..];
        let text = String::from_utf8_lossy(tail);
        let trimmed = text.split_once('\n').map(|(_, rest)| rest).unwrap_or(&text);
        Ok(format!("⚠ Файл больше 2 МБ — показан хвост.\n{trimmed}"))
    } else {
        Ok(String::from_utf8_lossy(&data).to_string())
    }
}


pub fn mark_wizard_completed(data_dir: &Path) -> Result<(), String> {
    let settings_path = data_dir.join("settings.json");
    let (mut root, _) = read_settings_root_safe(data_dir);
    if !root.is_object() {
        root = serde_json::json!({});
    }
    root.as_object_mut()
        .ok_or_else(|| "settings.json: некорректный JSON".to_string())?
        .insert("wizard_completed".into(), serde_json::json!(true));
    let body = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    atomic_write_file(&settings_path, body.as_bytes())
}


#[cfg(test)]
mod settings_safety_tests {
    use super::*;

    #[test]
    fn atomic_write_creates_bak_and_content() {
        let dir = std::env::temp_dir().join(format!("cc_atomic_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("settings.json");
        std::fs::write(&target, br#"{"a":1}"#).unwrap();
        atomic_write_file(&target, br#"{"a":2}"#).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), r#"{"a":2}"#);
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.json.bak")).unwrap(),
            r#"{"a":1}"#
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_settings_recovers_from_bak() {
        let dir = std::env::temp_dir().join(format!("cc_safe_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), b"not json at all").unwrap();
        std::fs::write(
            dir.join("settings.json.bak"),
            br#"{"connection":{"ssh_login":"tc"}}"#,
        )
        .unwrap();
        let (root, warning) = read_settings_root_safe(&dir);
        assert!(warning.is_some());
        assert_eq!(root["connection"]["ssh_login"], "tc");
        assert!(dir.join("settings.json").is_file());
        let corrupt: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
            .collect();
        assert_eq!(corrupt.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}













