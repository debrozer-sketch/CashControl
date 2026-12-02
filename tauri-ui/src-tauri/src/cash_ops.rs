use std::collections::HashMap;
use std::path::Path;

#[cfg(windows)]
fn spawn_no_window(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000);
    cmd.spawn()
}

#[cfg(not(windows))]
fn spawn_no_window(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    cmd.spawn()
}
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use cc_crypto::fernet::Fernet;
use cc_ssh::{AutoTrustGate, EventBus, HostKeyGate, SshSession};
use serde::{Deserialize, Serialize};

const ENTROPY: &[u8] = b"CashControl.keystore.v1";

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
struct ConnCfg {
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
            ssh_login: "tc".to_string(),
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

fn apply_alias(aliases: &HashMap<String, String>, key: &str, default_val: String) -> String {
    aliases.get(key).cloned().unwrap_or(default_val)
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

#[derive(Default)]
struct UsbMap {
    by_path: HashMap<String, String>,
    by_id: HashMap<String, String>,
}

fn load_usb_map(data_dir: &Path) -> UsbMap {
    let mut map = UsbMap::default();
    let path = data_dir.join("usb_id_mapping.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return map;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return map;
    };
    let Some(obj) = val.as_object() else {
        return map;
    };
    for (name, entry) in obj {
        if name.starts_with('_') {
            continue;
        }
        if let Some(paths) = entry.get("device_paths").and_then(|v| v.as_array()) {
            for p in paths {
                if let Some(s) = p.as_str() {
                    map.by_path.insert(s.to_string(), name.clone());
                }
            }
        }
        if let Some(ids) = entry.get("usb_ids").and_then(|v| v.as_array()) {
            for id in ids {
                if let Some(s) = id.as_str() {
                    map.by_id.insert(s.to_ascii_lowercase(), name.clone());
                }
            }
        }
    }
    map
}

fn lookup_usb(port: &str, map: &UsbMap) -> (String, Option<Vec<String>>) {
    if let Some(name) = map.by_path.get(port) {
        let ids: Vec<String> = map
            .by_id
            .iter()
            .filter(|(_, n)| *n == name)
            .map(|(id, _)| id.clone())
            .collect();
        return (name.clone(), Some(ids));
    }
    if let Some(rest) = port.strip_prefix("/dev/ttyS") {
        if let Ok(n) = rest.parse::<u32>() {
            return (format!("COM{}", n + 1), None);
        }
    }
    if let Some(rest) = port.strip_prefix("/dev/ttyUSB") {
        if let Ok(n) = rest.parse::<u32>() {
            return (format!("USB{n}"), None);
        }
    }
    (port.to_string(), None)
}

fn load_conn_cfg(data_dir: &Path) -> (ConnCfg, Vec<String>) {
    let settings_path = data_dir.join("settings.json");
    let cfg: SettingsFile = std::fs::read_to_string(settings_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let mut passwords = Vec::new();
    let ks_path = data_dir.join(".keystore");
    if let Ok(raw) = std::fs::read(ks_path) {
        let key_bytes = cc_crypto::dpapi_unprotect(&raw, ENTROPY).unwrap_or(raw);
        if let Ok(key) = String::from_utf8(key_bytes) {
            if let Ok(f) = Fernet::new(&key) {
                for tok in &cfg.connection.ssh_passwords_encrypted {
                    if let Ok(plain) = f.decrypt(tok) {
                        if let Ok(p) = String::from_utf8(plain) {
                            if !p.is_empty() {
                                passwords.push(p);
                            }
                        }
                    }
                }
            }
        }
    }
    (cfg.connection, passwords)
}


pub fn load_db_cfg(data_dir: &Path) -> (String, u16, Vec<String>) {
    let settings_path = data_dir.join("settings.json");
    let cfg: SettingsFile = std::fs::read_to_string(settings_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let mut passwords = Vec::new();
    let ks_path = data_dir.join(".keystore");
    if let Ok(raw) = std::fs::read(ks_path) {
        let key_bytes = cc_crypto::dpapi_unprotect(&raw, ENTROPY).unwrap_or(raw);
        if let Ok(key) = String::from_utf8(key_bytes) {
            if let Ok(f) = Fernet::new(&key) {
                for tok in &cfg.connection.db_passwords_encrypted {
                    if let Ok(plain) = f.decrypt(tok) {
                        if let Ok(p) = String::from_utf8(plain) {
                            if !p.is_empty() {
                                passwords.push(p);
                            }
                        }
                    }
                }
            }
        }
    }
    if passwords.is_empty() {
        // Если отдельные пароли БД не заданы, используем дефолтный пароль или SSH-пароли
        let (_, ssh_pw) = load_conn_cfg(data_dir);
        passwords = ssh_pw;
    }
    (cfg.connection.db_login, cfg.connection.db_port, passwords)
}

pub fn get_ssh_settings(data_dir: &Path) -> SshSettingsDto {
    let (cfg, passwords) = load_conn_cfg(data_dir);
    SshSettingsDto {
        ssh_login: cfg.ssh_login,
        ssh_port: cfg.ssh_port,
        ssh_passwords: passwords,
        data_dir: data_dir.display().to_string(),
    }
}

pub fn save_ssh_settings(
    data_dir: &Path,
    ssh_login: String,
    ssh_port: u16,
    ssh_passwords: Vec<String>,
) -> Result<(), String> {
    let ks_path = data_dir.join(".keystore");
    let key = if ks_path.is_file() {
        let raw = std::fs::read(&ks_path).map_err(|e| e.to_string())?;
        let key_bytes = cc_crypto::dpapi_unprotect(&raw, ENTROPY).unwrap_or(raw);
        String::from_utf8(key_bytes).map_err(|e| e.to_string())?
    } else {
        let k = cc_crypto::fernet::generate_key();
        let blob = cc_crypto::dpapi_protect(k.as_bytes(), ENTROPY).map_err(|e| format!("{e:?}"))?;
        std::fs::write(&ks_path, blob).map_err(|e| e.to_string())?;
        k
    };
    let f = Fernet::new(&key).map_err(|e| format!("{e:?}"))?;
    let encrypted: Vec<String> = ssh_passwords
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| f.encrypt(s.as_bytes()))
        .collect();

    let settings_path = data_dir.join("settings.json");
    let (mut root, _) = read_settings_root_safe(data_dir);
    if !root.is_object() {
        root = serde_json::json!({});
    }
    let conn = root
        .as_object_mut()
        .unwrap()
        .entry("connection")
        .or_insert_with(|| serde_json::json!({}));
    if let Some(obj) = conn.as_object_mut() {
        obj.insert("ssh_login".into(), serde_json::json!(ssh_login.trim()));
        obj.insert("ssh_port".into(), serde_json::json!(ssh_port));
        obj.insert("ssh_passwords_encrypted".into(), serde_json::json!(encrypted));
    }
    let body = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    atomic_write_file(&settings_path, body.as_bytes())
}

pub(crate) async fn connect_ssh(host: &str, data_dir: &Path) -> Result<SshSession, String> {
    let (cfg, passwords) = load_conn_cfg(data_dir);
    let known_hosts = data_dir.join("known_hosts");
    let (events, _rx) = EventBus::new(16);
    let gate: Arc<dyn HostKeyGate> = Arc::new(AutoTrustGate);
    let pw_cnt = passwords.len();
    let login = cfg.ssh_login.clone();
    let session = SshSession::new(
        host.to_string(),
        cfg.ssh_port,
        cfg.ssh_login,
        passwords,
        known_hosts,
        gate,
        events,
        Duration::from_secs_f64(cfg.connect_timeout.max(1.0)),
        Duration::from_secs_f64(cfg.timeout.max(1.0)),
        4,
        None,
        2,
        Duration::from_secs(1),
    );
    session
        .connect()
        .await
        .map_err(|e| format!("SSH ({login}, паролей={pw_cnt}, data={}): {e}", data_dir.display()))?;
    Ok(session)
}

fn resolve_cash_type(modules_xml: &str) -> &'static str {
    let low = modules_xml.to_ascii_lowercase();
    if low.contains("sco-v3") || low.contains("scov3") {
        "sco3"
    } else if low.contains("touch") {
        "touch"
    } else if low.contains("sco") {
        "sco"
    } else if low.contains("pos") {
        "pos"
    } else {
        "unknown"
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CustomCashTypeFile {
    cash_type: CustomCashTypeDef,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CustomCashTypeDef {
    id: String,
    #[allow(dead_code)]
    name: String,
    match_any: Vec<String>,
}

fn resolve_cash_type_dynamic(app_root: &Path, modules_xml: &str) -> String {
    let low = modules_xml.to_ascii_lowercase();
    let dir = app_root.join("cash_types");
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            if let Ok(raw) = std::fs::read_to_string(&p) {
                if let Ok(parsed) = toml::from_str::<CustomCashTypeFile>(&raw) {
                    let id = parsed.cash_type.id.trim();
                    if !id.is_empty()
                        && parsed
                            .cash_type
                            .match_any
                            .iter()
                            .any(|m| !m.is_empty() && low.contains(&m.to_ascii_lowercase()))
                    {
                        return id.to_string();
                    }
                }
            }
        }
    }
    resolve_cash_type(modules_xml).to_string()
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CollectorTomlFile {
    collector: Option<CollectorMeta>,
    fields: Vec<CollectorField>,
    rule: Vec<DiagnosticRule>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CollectorMeta {
    name: String,
    label: String,
    group: String,
    cash_types: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CollectorField {
    key: String,
    label: String,
    command: String,
    fallback: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct DiagnosticRule {
    section: String,
    key: String,
    op: String,
    value: String,
    message: String,
    label: String,
    severity: String,
    cash_types: Vec<String>,
}

fn eval_rule_op(op: &str, actual: Option<&str>, expected: &str) -> bool {
    let val = actual.unwrap_or("").trim();
    match op.trim() {
        "==" => val == expected.trim(),
        "!=" => !val.is_empty() && val != expected.trim(),
        "contains" => val.to_ascii_lowercase().contains(&expected.trim().to_ascii_lowercase()),
        "is_null" => val.is_empty(),
        "not_null" => !val.is_empty(),
        ">" => val.parse::<f64>().ok().zip(expected.trim().parse::<f64>().ok()).is_some_and(|(a, b)| a > b),
        "<" => val.parse::<f64>().ok().zip(expected.trim().parse::<f64>().ok()).is_some_and(|(a, b)| a < b),
        ">=" => val.parse::<f64>().ok().zip(expected.trim().parse::<f64>().ok()).is_some_and(|(a, b)| a >= b),
        "<=" => val.parse::<f64>().ok().zip(expected.trim().parse::<f64>().ok()).is_some_and(|(a, b)| a <= b),
        _ => false,
    }
}

// ── Универсальный конструктор коллекторов (collectors/*.toml, новый формат) ──

#[derive(serde::Deserialize, Default, Clone)]
#[serde(default)]
struct CustomCollectorMeta {
    id: String,
    section: String,
    order: i32,
    cash_types: Vec<String>,
}

fn custom_default_order() -> i32 {
    50
}

#[derive(serde::Deserialize, Default, Clone)]
#[serde(default)]
struct CustomFieldDef {
    key: String,
    label: String,
    command: String,
    fallback: String,
    hide_if_empty: bool,
    map: std::collections::HashMap<String, String>,
}

#[derive(serde::Deserialize, Default, Clone)]
#[serde(default)]
struct CustomRuleDef {
    key: String,
    op: String,
    value: String,
    target_section: String,
    label: String,
    message: String,
    severity: String,
    fix_label: String,
    fix_command: String,
    fix_confirm: bool,
    cash_types: Vec<String>,
}

#[derive(serde::Deserialize, Default, Clone)]
#[serde(default)]
struct CustomCollectorFile {
    collector: CustomCollectorMeta,
    fields: Vec<CustomFieldDef>,
    rules: Vec<CustomRuleDef>,
    // Обратная совместимость со старыми [[rule]]
    rule: Vec<CustomRuleDef>,
}

fn load_custom_collector_files(app_root: &Path) -> Vec<(String, CustomCollectorFile)> {
    let dir = app_root.join("collectors");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("toml") {
            continue;
        }
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.starts_with('_'))
            .unwrap_or(false)
        {
            continue;
        }
        let fname = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(parsed) = toml::from_str::<CustomCollectorFile>(&raw) else {
            continue;
        };
        // Старый формат (collector.name/group без id) обрабатывается легаси-движком
        if parsed.collector.id.trim().is_empty() {
            continue;
        }
        out.push((fname, parsed));
    }
    out.sort_by(|a, b| {
        a.1.collector
            .order
            .cmp(&b.1.collector.order)
            .then(a.0.cmp(&b.0))
    });
    out
}

fn custom_eval_rule_op(actual: &str, op: &str, expected: &str) -> bool {
    let a = actual.trim();
    let e = expected.trim();
    match op.trim() {
        "==" => a == e,
        "!=" => a != e,
        "contains" => a.contains(e),
        "not_contains" => !a.contains(e),
        "starts_with" => a.starts_with(e),
        "ends_with" => a.ends_with(e),
        "empty" | "is_null" => a.is_empty() || a == "—",
        "not_empty" | "not_null" => !a.is_empty() && a != "—",
        ">" => a
            .parse::<f64>()
            .ok()
            .zip(e.parse::<f64>().ok())
            .map(|(x, y)| x > y)
            .unwrap_or(false),
        "<" => a
            .parse::<f64>()
            .ok()
            .zip(e.parse::<f64>().ok())
            .map(|(x, y)| x < y)
            .unwrap_or(false),
        ">=" => a
            .parse::<f64>()
            .ok()
            .zip(e.parse::<f64>().ok())
            .map(|(x, y)| x >= y)
            .unwrap_or(false),
        "<=" => a
            .parse::<f64>()
            .ok()
            .zip(e.parse::<f64>().ok())
            .map(|(x, y)| x <= y)
            .unwrap_or(false),
        _ => false,
    }
}

fn extract_sw_version(modules_xml: &str) -> Option<String> {
    let open = modules_xml.find('<')?;
    let end = modules_xml[open..].find('>')? + open;
    let tag = &modules_xml[open + 1..end];
    let pos = tag.find("productVersion")?;
    let after = &tag[pos + "productVersion".len()..];
    let eq = after.find('=')?;
    let after = after[eq + 1..].trim_start();
    let quote = after.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let after = &after[1..];
    let close = after.find(quote)?;
    let ver = after[..close].trim();
    if ver.is_empty() { None } else { Some(ver.to_string()) }
}

fn xml_prop(xml: &str, wanted: &str) -> Option<String> {
    let needle = format!("key=\"{wanted}\"");
    let pos = xml.find(&needle)?;
    let tail = &xml[pos + needle.len()..];
    let vpos = tail.find("value=\"")?;
    let rest = &tail[vpos + 7..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn xml_props_all(xml: &str, wanted: &str) -> Vec<String> {
    let needle = format!("key=\"{wanted}\"");
    let mut out = Vec::new();
    let mut idx = 0;
    while let Some(pos) = xml[idx..].find(&needle) {
        let start = idx + pos + needle.len();
        if let Some(vpos) = xml[start..].find("value=\"") {
            let vstart = start + vpos + 7;
            if let Some(end) = xml[vstart..].find('"') {
                out.push(xml[vstart..vstart + end].to_string());
                idx = vstart + end + 1;
                continue;
            }
        }
        break;
    }
    out
}

fn parse_fr(ini: &str) -> Option<String> {
    let mut port: Option<String> = None;
    let mut model: Option<String> = None;
    for line in ini.lines() {
        let Some((k, v)) = line.trim().split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key.eq_ignore_ascii_case("physical_port") {
            port = Some(val.to_string());
        } else if key.eq_ignore_ascii_case("model") {
            model = Some(val.to_string());
        }
    }
    let raw = port?;
    if raw.is_empty() {
        return None;
    }
    if let Some(rest) = raw.strip_prefix("/dev/ttyS") {
        if let Ok(n) = rest.parse::<u32>() {
            return Some(format!("COM{}", n + 1));
        }
    }
    if raw.contains("PIRIT") || model.as_deref().unwrap_or("").contains("PIRIT") {
        return Some("USB (PIRIT)".to_string());
    }
    if raw.contains("usb") || raw.contains("ttyACM") || raw.contains("ttyUSB") {
        return Some("USB".to_string());
    }
    Some(raw)
}

fn parse_pinpad(ini: &str) -> Option<(String, bool)> {
    let mut com_port: Option<String> = None;
    let mut enable_usb = false;
    for line in ini.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        if k == "ComPort" {
            com_port = Some(v.to_string());
        } else if k == "EnableUSB" && (v == "1" || v.eq_ignore_ascii_case("true")) {
            enable_usb = true;
        }
    }
    let cp = com_port?;
    let val = if cp == "86" && enable_usb {
        "USB (EnableUSB)".to_string()
    } else if let Ok(n) = cp.parse::<u32>() {
        if enable_usb {
            format!("COM{n} (EnableUSB)")
        } else {
            format!("COM{n}")
        }
    } else if enable_usb {
        format!("COM{cp} (EnableUSB)")
    } else {
        format!("COM{cp}")
    };
    Some((val, enable_usb))
}

fn parse_display(xml: &str) -> Option<String> {
    let raw = xml_prop(xml, "port")?;
    if raw.is_empty() {
        return None;
    }
    if let Some(rest) = raw.strip_prefix("/dev/ttyS") {
        if let Ok(n) = rest.parse::<u32>() {
            return Some(format!("COM{} (Штрих-Т)", n + 1));
        }
    }
    if raw.contains("usb") {
        return Some("USB (Штрих-Т)".to_string());
    }
    Some(raw)
}

fn section_between<'a>(text: &'a str, start_marker: &str, end_marker: Option<&str>) -> &'a str {
    let Some(s) = text.split(start_marker).nth(1) else {
        return "";
    };
    match end_marker {
        Some(em) => s.split(em).next().unwrap_or(""),
        None => s,
    }
}

pub async fn collect_cash_info(ip: &str, app_root: &Path, data_dir: &Path) -> CashInfoResponse {
    let session = match connect_ssh(ip, data_dir).await {
        Ok(s) => s,
        Err(err) => {
            return CashInfoResponse {
                online: false,
                status_text: err.clone(),
                sections: vec![UiSectionDto {
                    title: "Подключение".into(),
                    rows: vec![UiRowDto {
                        k: "Ошибка".into(),
                        v: err,
                        cls: "warning".into(),
                        fix: None,
                        alias_key: None, fix_label: None, fix_confirm: None,
                    }],
                }],
            };
        }
    };

    let probe_res = session.exec(&cc_info::probe::script(), Some(Duration::from_secs(10))).await;
    let hw_res = session.exec(&cc_info::batch::hw_script(), Some(Duration::from_secs(10))).await;
    let extra_script = concat!(
        "PSQL=$(command -v psql 2>/dev/null || ls /usr/local/bin/psql /usr/bin/psql /usr/local/pgsql/bin/psql /opt/postgresql/*/bin/psql 2>/dev/null | head -1); ",
        "echo '===MOD==='; cat /home/tc/storage/crystal-cash/config/register-modules.xml 2>/dev/null; ",
        "echo '===DNS==='; cat /etc/resolv.conf 2>/dev/null; ",
        "echo '===LOY==='; cat /home/tc/storage/crystal-cash/config/plugins/loymax.properties 2>/dev/null; ",
        "echo '===QRID==='; cat /home/tc/storage/crystal-cash/config/plugins/bank-gazprom_sbp-config.xml 2>/dev/null; ",
        "echo '===FR==='; cat /home/tc/storage/comproxy/ComProxy.ini 2>/dev/null; ",
        "echo '===PINPAD==='; cat /home/tc/storage/crystal-cash/banks/sberbank/linux/pinpad.ini /opt/tce/storage/crystal-cash/banks/sberbank/linux/pinpad.ini 2>/dev/null; ",
        "echo '===DBDNS==='; [ -n \"$PSQL\" ] && \"$PSQL\" -U postgres -d catalog -t -A -c \"SELECT property_key || '=' || property_value FROM sales_management_properties WHERE property_key IN ('DNS1','DNS2');\" 2>/dev/null; ",
        "echo '===DRAWER==='; [ -n \"$PSQL\" ] && \"$PSQL\" -U postgres -d catalog -t -A -c \"SELECT property_value FROM sales_management_properties WHERE property_key = 'retailOnlyDrawerClose';\" 2>/dev/null; ",
        "echo '===RANKS==='; [ -n \"$PSQL\" ] && \"$PSQL\" -U postgres -d catalog -t -A -c \"SELECT property_value FROM sales_management_properties WHERE property_key = 'paymentTypeRanks';\" 2>/dev/null"
    );
    let extra_res = session.exec(extra_script, Some(Duration::from_secs(12))).await;

    let extra_text = extra_res
        .as_ref()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let mod_part = section_between(&extra_text, "===MOD===", Some("===DNS==="));
    let cash_type = resolve_cash_type_dynamic(app_root, mod_part);

    let mut facts: HashMap<(String, String), String> = HashMap::new();
    let used_pw = session.successful_password_async().await.unwrap_or_default();
    facts.insert(("connection".into(), "ssh_password_used".into()), used_pw.clone());
    facts.insert(("cash".into(), "type".into()), cash_type.clone());

    // ── Новый универсальный движок: батч всех полей одним SSH-запросом ──
    let custom_files = load_custom_collector_files(app_root);
    let mut custom_raw: HashMap<String, String> = HashMap::new();
    let mut batch_fields: Vec<(&CustomFieldDef, String)> = Vec::new(); // (field, fname)
    for (fname, file) in &custom_files {
        if !file.collector.cash_types.is_empty()
            && !file
                .collector
                .cash_types
                .iter()
                .any(|t| t.trim() == cash_type)
        {
            continue;
        }
        for field in &file.fields {
            if field.command.trim().is_empty() {
                continue;
            }
            batch_fields.push((field, fname.clone()));
        }
    }
    if !batch_fields.is_empty() {
        let mut script = String::new();
        for (i, (field, _)) in batch_fields.iter().enumerate() {
            script.push_str(&format!(
                "echo '===CC_F_{i}==='; ( {} ) 2>/dev/null\n",
                field.command.trim()
            ));
        }
        if let Ok(out) = session.exec(&script, Some(Duration::from_secs(20))).await {
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            for (i, (field, _)) in batch_fields.iter().enumerate() {
                let marker = format!("===CC_F_{i}===");
                let next_marker = format!("===CC_F_{}===", i + 1);
                let chunk = match text.find(&marker) {
                    Some(pos) => {
                        let rest = &text[pos + marker.len()..];
                        match rest.find(&next_marker) {
                            Some(end) => rest[..end].to_string(),
                            None => rest.to_string(),
                        }
                    }
                    None => String::new(),
                };
                let val = chunk
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("")
                    .to_string();
                custom_raw.insert(field.key.trim().to_string(), val);
            }
        }
    }
    custom_raw.insert("ip".into(), ip.to_string());
    custom_raw.insert("cash_type".into(), cash_type.clone());
    custom_raw.insert("ssh_password_used".into(), used_pw.clone());

    let mut custom_rows: Vec<(String, UiRowDto)> = Vec::new();
    let collectors_dir = app_root.join("collectors");
    if let Ok(entries) = std::fs::read_dir(&collectors_dir) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            if p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("_builtin_"))
                .unwrap_or(false)
            {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&p) else { continue };
            let Ok(parsed) = toml::from_str::<CollectorTomlFile>(&raw) else { continue };
            let Some(meta) = parsed.collector else { continue };
            let meta_name = meta.name.trim().to_string();
            if meta_name.is_empty() || parsed.fields.is_empty() {
                continue;
            }
            if !meta.cash_types.is_empty()
                && !meta.cash_types.iter().any(|t| t.trim() == cash_type)
            {
                continue;
            }
            for field in &parsed.fields {
                if field.command.trim().is_empty() {
                    continue;
                }
                let out = match session
                    .exec(&field.command, Some(Duration::from_secs(6)))
                    .await
                {
                    Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_string(),
                    Err(_) => String::new(),
                };
                let val = if out.is_empty() {
                    field.fallback.clone()
                } else {
                    out
                };
                facts.insert((meta_name.clone(), field.key.trim().to_string()), val.clone());
                let row = UiRowDto {
                    k: if field.label.is_empty() {
                        field.key.trim().to_string()
                    } else {
                        field.label.trim().to_string()
                    },
                    v: val,
                    cls: "".into(),
                    fix: None,
                    alias_key: None, fix_label: None, fix_confirm: None,
                };
                custom_rows.push((meta.group.trim().to_string(), row));
            }
        }
    }

    session.disconnect().await;

    let usb_map = load_usb_map(data_dir);
    let mut kassa_rows = vec![UiRowDto {
        k: "IP".into(),
        v: ip.to_string(),
        cls: "".into(),
        fix: None,
        alias_key: None, fix_label: None, fix_confirm: None,
    }];

    let cash_type = cash_type.as_str();
    kassa_rows.push(UiRowDto {
        k: "Тип кассы".into(),
        v: cash_type.to_string(),
        cls: "".into(),
        fix: None,
        alias_key: None, fix_label: None, fix_confirm: None,
    });
    if let Some(ver) = extract_sw_version(mod_part) {
        kassa_rows.push(UiRowDto {
            k: "Версия ПО".into(),
            v: ver,
            cls: "".into(),
            fix: None,
            alias_key: None, fix_label: None, fix_confirm: None,
        });
    }

    if let Ok(out) = &probe_res {
        let probe = cc_info::probe::parse(&String::from_utf8_lossy(&out.stdout));
        if let Some(cpu) = probe.cpu_model {
            kassa_rows.push(UiRowDto { k: "Процессор".into(), v: cpu, cls: "".into(), fix: None, alias_key: None, fix_label: None, fix_confirm: None });
        }
        if let Some(os_t) = probe.os_type {
            let os_v = probe.os_version.unwrap_or_default();
            kassa_rows.push(UiRowDto {
                k: "ОС".into(),
                v: format!("{os_t} {os_v}").trim().to_string(),
                cls: "".into(),
                fix: None,
                alias_key: None, fix_label: None, fix_confirm: None,
            });
        }
    }

    let mut hw_rows = Vec::new();
    let user_aliases = aliases_list(data_dir);
    let fr_part = section_between(&extra_text, "===FR===", Some("===PINPAD==="));
    if let Some(fr) = parse_fr(fr_part) {
        hw_rows.push(UiRowDto { k: "ФР подключён".into(), v: apply_alias(&user_aliases, "hw:fr:", fr), cls: "".into(), fix: None, alias_key: Some("hw:fr:".into()), fix_label: None, fix_confirm: None });
    }
    let pinpad_part = section_between(&extra_text, "===PINPAD===", Some("===DBDNS==="));
    let mut bank_enable_usb = false;
    if let Some((bank, en_usb)) = parse_pinpad(pinpad_part) {
        hw_rows.push(UiRowDto { k: "Банк".into(), v: apply_alias(&user_aliases, "hw:bank:", bank), cls: "".into(), fix: None, alias_key: Some("hw:bank:".into()), fix_label: None, fix_confirm: None });
        bank_enable_usb = en_usb;
    }

    if let Ok(out) = &hw_res {
        let hw: HashMap<&str, String> = cc_info::batch::parse_sections(&String::from_utf8_lossy(&out.stdout));
        let found_ids: Vec<String> = hw
            .get("usb_ids")
            .map(|s| s.lines().map(|l| l.trim().to_ascii_lowercase()).filter(|l| !l.is_empty()).collect())
            .unwrap_or_default();

        if let Some(sc_xml) = hw.get("scanner") {
            let ports = xml_props_all(sc_xml, "port");
            let multi = ports.len() > 1;
            for (i, port) in ports.into_iter().enumerate() {
                let (name, ids) = lookup_usb(&port, &usb_map);
                let mut val = name;
                let mut key = format!("port:{port}");
                if let Some(ref list) = ids {
                    let conn = list.iter().any(|id| found_ids.contains(id));
                    val.push_str(if conn { " — подключено" } else { " — отключено" });
                    if let Some(matched) = list.iter().find(|id| found_ids.contains(*id)) {
                        key = format!("usb:{matched}");
                    }
                }
                let lbl = if multi { format!("Сканер N{}", i + 1) } else { "Сканер".into() };
                hw_rows.push(UiRowDto { k: lbl, v: apply_alias(&user_aliases, &key, val), cls: "".into(), fix: None, alias_key: Some(key), fix_label: None, fix_confirm: None });
            }
        }
        for key in ["scales_shtrih", "scales_massa", "scales"] {
            if let Some(xml) = hw.get(key) {
                let ports = xml_props_all(xml, "port");
                if !ports.is_empty() {
                    let multi = ports.len() > 1;
                    for (i, port) in ports.into_iter().enumerate() {
                        let (name, ids) = lookup_usb(&port, &usb_map);
                        let mut val = name;
                        let mut key = format!("port:{port}");
                        if let Some(ref list) = ids {
                            let conn = list.iter().any(|id| found_ids.contains(id));
                            val.push_str(if conn { " — подключено" } else { " — отключено" });
                            if let Some(matched) = list.iter().find(|id| found_ids.contains(*id)) {
                                key = format!("usb:{matched}");
                            }
                        }
                        let lbl = if multi { format!("Весы N{}", i + 1) } else { "Весы".into() };
                        hw_rows.push(UiRowDto { k: lbl, v: apply_alias(&user_aliases, &key, val), cls: "".into(), fix: None, alias_key: Some(key), fix_label: None, fix_confirm: None });
                    }
                    break;
                }
            }
        }
        if let Some(disp) = hw.get("display").and_then(|x| parse_display(x)) {
            hw_rows.push(UiRowDto { k: "Дисплей покупателя".into(), v: apply_alias(&user_aliases, "hw:display:", disp), cls: "".into(), fix: None, alias_key: Some("hw:display:".into()), fix_label: None, fix_confirm: None });
        }
        if let Some(kb) = hw.get("keyboard").and_then(|x| xml_prop(x, "localizedName")) {
            hw_rows.push(UiRowDto { k: "Клавиатура".into(), v: apply_alias(&user_aliases, "hw:kb:", kb), cls: "".into(), fix: None, alias_key: Some("hw:kb:".into()), fix_label: None, fix_confirm: None });
        }
    }
    if hw_rows.is_empty() {
        hw_rows.push(UiRowDto { k: "Оборудование".into(), v: "нет данных".into(), cls: "muted".into(), fix: None, alias_key: None, fix_label: None, fix_confirm: None });
    }

    let mut other_rows = Vec::new();
    let mut problem_rows = Vec::new();

    let loy_part = section_between(&extra_text, "===LOY===", Some("===QRID==="));
    if let Some(login) = loy_part.lines().find_map(|l| l.trim().strip_prefix("loymax.login=")) {
        other_rows.push(UiRowDto { k: "Loymax".into(), v: login.trim().to_string(), cls: "".into(), fix: None, alias_key: None, fix_label: None, fix_confirm: None });
    }

    let dns_part = section_between(&extra_text, "===DNS===", Some("===LOY==="));
    let db_dns_part = section_between(&extra_text, "===DBDNS===", Some("===DRAWER==="));
    let servers: Vec<&str> = dns_part
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver "))
        .map(str::trim)
        .collect();
    let dns_str = if servers.is_empty() { "не заданы".to_string() } else { servers.join(", ") };
    other_rows.push(UiRowDto { k: "DNS".into(), v: dns_str.clone(), cls: "".into(), fix: None, alias_key: None, fix_label: None, fix_confirm: None });

    let mut db_dns1 = "";
    let mut db_dns2 = "";
    for line in db_dns_part.lines() {
        if let Some(v) = line.trim().strip_prefix("DNS1=") {
            db_dns1 = v.trim();
        } else if let Some(v) = line.trim().strip_prefix("DNS2=") {
            db_dns2 = v.trim();
        }
    }
    let db_ok = db_dns1 == "77.88.8.8" && db_dns2 == "192.168.0.254";
    if servers.iter().any(|s| *s == "8.8.8.8") || servers.is_empty() || (!db_dns1.is_empty() && !db_ok) {
        let msg = if db_dns1.is_empty() && db_dns2.is_empty() {
            format!("Некорректный DNS {dns_str}, в БД записи нет")
        } else {
            format!("DNS в БД: {db_dns1}, {db_dns2} (ожидается 77.88.8.8, 192.168.0.254)")
        };
        problem_rows.push(UiRowDto {
            k: "DNS".into(),
            v: msg,
            cls: "warning".into(),
            fix: Some("fix_dns".into()),
            alias_key: None, fix_label: None, fix_confirm: None,
        });
    }

    let qrid_part = section_between(&extra_text, "===QRID===", Some("===FR==="));
    let qrid = xml_prop(qrid_part, "cashLinkQrId").unwrap_or_default();
    if qrid.trim().is_empty() {
        other_rows.push(UiRowDto {
            k: "QRID (Газпром СБП)".into(),
            v: "cashLinkQrId пустой".into(),
            cls: "muted".into(),
            fix: None,
            alias_key: None, fix_label: None, fix_confirm: None,
        });
    } else {
        other_rows.push(UiRowDto {
            k: "QRID (Газпром СБП)".into(),
            v: qrid.trim().to_string(),
            cls: "".into(),
            fix: None,
            alias_key: None, fix_label: None, fix_confirm: None,
        });
    }
    if bank_enable_usb {
        problem_rows.push(UiRowDto {
            k: "Банк".into(),
            v: "EnableUSB=1".into(),
            cls: "warning".into(),
            fix: None,
            alias_key: None, fix_label: None, fix_confirm: None,
        });
    }

    let drawer_part = section_between(&extra_text, "===DRAWER===", Some("===RANKS===")).trim();
    if drawer_part.eq_ignore_ascii_case("true") {
        problem_rows.push(UiRowDto {
            k: "Денежный ящик".into(),
            v: "retailOnlyDrawerClose=true (возможна ошибка «Закройте денежный ящик»)".into(),
            cls: "warning".into(),
            fix: Some("fix_drawer_close".into()),
            alias_key: None, fix_label: None, fix_confirm: None,
        });
    }

    if cash_type == "sco3" {
        let ranks_part = section_between(&extra_text, "===RANKS===", None).trim();
        if ranks_part.is_empty() {
            problem_rows.push(UiRowDto {
                k: "Ранги оплат".into(),
                v: "paymentTypeRanks не задан в БД catalog".into(),
                cls: "warning".into(),
                fix: None,
                alias_key: None, fix_label: None, fix_confirm: None,
            });
        } else {
            other_rows.push(UiRowDto { k: "Ранги оплат".into(), v: ranks_part.to_string(), cls: "".into(), fix: None, alias_key: None, fix_label: None, fix_confirm: None });
        }
    }

    facts.insert(("other".into(), "dns".into()), dns_str.clone());
    facts.insert(("other".into(), "qrid".into()), qrid.trim().to_string());

    for (group, row) in custom_rows {
        match group.as_str() {
            "cash" => kassa_rows.push(row),
            "hardware" => hw_rows.push(row),
            _ => other_rows.push(row),
        }
    }

    if let Ok(entries) = std::fs::read_dir(app_root.join("collectors")) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            if p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("_builtin_"))
                .unwrap_or(false)
            {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&p) else { continue };
            let Ok(parsed) = toml::from_str::<CollectorTomlFile>(&raw) else { continue };
            for rule in &parsed.rule {
                if rule.key.trim().is_empty() {
                    continue;
                }
                if !rule.cash_types.is_empty()
                    && !rule.cash_types.iter().any(|t| t.trim() == cash_type)
                {
                    continue;
                }
                let actual = facts
                    .get(&(rule.section.trim().to_string(), rule.key.trim().to_string()))
                    .map(String::as_str);
                if eval_rule_op(&rule.op, actual, &rule.value) {
                    let actual_s = actual.unwrap_or("");
                    let msg = rule.message.replace("{value}", actual_s);
                    let cls = if rule.severity == "error" { "error" } else { "warning" }.to_string();
                    problem_rows.push(UiRowDto {
                        k: if rule.label.is_empty() { rule.key.clone() } else { rule.label.clone() },
                        v: msg,
                        cls,
                        fix: None,
                        alias_key: None, fix_label: None, fix_confirm: None,
                    });
                }
            }
        }
    }

    let mut custom_section_rows: Vec<(i32, String, Vec<UiRowDto>)> = Vec::new();
    for (fname, file) in &custom_files {
        if !file.collector.cash_types.is_empty()
            && !file
                .collector
                .cash_types
                .iter()
                .any(|t| t.trim() == cash_type)
        {
            continue;
        }
        let section = if file.collector.section.trim().is_empty() {
            "Прочее"
        } else {
            file.collector.section.trim()
        };
        let mut rows: Vec<UiRowDto> = Vec::new();
        for field in &file.fields {
            let raw = custom_raw
                .get(field.key.trim())
                .cloned()
                .unwrap_or_default();
            if field.hide_if_empty && raw.trim().is_empty() {
                continue;
            }
            let val = if raw.trim().is_empty() {
                field.fallback.clone()
            } else {
                raw.clone()
            };
            let mapped = field
                .map
                .get(&val)
                .cloned()
                .unwrap_or(val);
            rows.push(UiRowDto {
                k: if field.label.trim().is_empty() {
                    field.key.trim().to_string()
                } else {
                    field.label.trim().to_string()
                },
                v: mapped,
                cls: String::new(),
                fix: None,
                alias_key: None,
                fix_label: None,
                fix_confirm: None,
            });
        }
        if rows.is_empty() {
            continue;
        }
        match section {
            "Касса" => kassa_rows.append(&mut rows),
            "Оборудование" => hw_rows.append(&mut rows),
            "Проблемы" => problem_rows.append(&mut rows),
            "Прочее" | "" => other_rows.append(&mut rows),
            other => custom_section_rows.push((
                file.collector.order,
                other.to_string(),
                rows,
            )),
        }
    }

    // ── Правила нового движка ──
    for (fname, file) in &custom_files {
        if !file.collector.cash_types.is_empty()
            && !file
                .collector
                .cash_types
                .iter()
                .any(|t| t.trim() == cash_type)
        {
            continue;
        }
        let all_rules: Vec<&CustomRuleDef> =
            file.rules.iter().chain(file.rule.iter()).collect();
        for (ridx, rule) in all_rules.into_iter().enumerate() {
            if rule.key.trim().is_empty() {
                continue;
            }
            if !rule.cash_types.is_empty()
                && !rule.cash_types.iter().any(|t| t.trim() == cash_type)
            {
                continue;
            }
            let actual = custom_raw
                .get(rule.key.trim())
                .map(String::as_str)
                .unwrap_or("");
            if custom_eval_rule_op(actual, &rule.op, &rule.value) {
                let msg = rule.message.replace("{value}", actual);
                let cls = if rule.severity == "error" {
                    "error"
                } else {
                    "warning"
                };
                let has_fix = !rule.fix_command.trim().is_empty();
                let row = UiRowDto {
                    k: if rule.label.trim().is_empty() {
                        rule.key.trim().to_string()
                    } else {
                        rule.label.trim().to_string()
                    },
                    v: msg,
                    cls: cls.to_string(),
                    fix: if has_fix {
                        Some(format!("toml:{fname}:{ridx}"))
                    } else {
                        None
                    },
                    alias_key: None,
                    fix_label: if has_fix && !rule.fix_label.trim().is_empty() {
                        Some(rule.fix_label.trim().to_string())
                    } else {
                        None
                    },
                    fix_confirm: if has_fix {
                        Some(rule.fix_confirm)
                    } else {
                        None
                    },
                };
                match rule.target_section.trim() {
                    "" | "Проблемы" => problem_rows.push(row),
                    "Касса" => kassa_rows.push(row),
                    "Оборудование" => hw_rows.push(row),
                    "Прочее" => other_rows.push(row),
                    other => {
                        if let Some(entry) = custom_section_rows
                            .iter_mut()
                            .find(|(_, t, _)| t == other)
                        {
                            entry.2.push(row);
                        } else {
                            custom_section_rows.push((file.collector.order, other.to_string(), vec![row]));
                        }
                    }
                }
            }
        }
    }

    let mut sections = vec![
        UiSectionDto { title: "Касса".into(), rows: kassa_rows },
        UiSectionDto { title: "Оборудование".into(), rows: hw_rows },
        UiSectionDto { title: "Прочее".into(), rows: other_rows },
    ];
    custom_section_rows.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    for (_, title, rows) in custom_section_rows {
        sections.push(UiSectionDto { title, rows });
    }
    if !problem_rows.is_empty() {
        sections.push(UiSectionDto { title: "Проблемы".into(), rows: problem_rows });
    }

    CashInfoResponse {
        online: true,
        status_text: format!("{ip}: данные обновлены"),
        sections,
    }
}

pub async fn exec_cash_action(
    ip: &str,
    action: &str,
    data_dir: &Path,
    app_root: &Path,
) -> Result<String, String> {
    let session = connect_ssh(ip, data_dir).await?;
    if let Some(rest) = action.strip_prefix("toml:") {
        let parts: Vec<&str> = rest.splitn(2, ':').collect();
        if parts.len() == 2 {
            let fname = parts[0];
            let ridx: usize = parts[1].parse().unwrap_or(usize::MAX);
            let files = load_custom_collector_files(app_root);
            if let Some((_, file)) = files.into_iter().find(|(n, _)| n == fname) {
                let all_rules: Vec<CustomRuleDef> = file
                    .rules
                    .iter()
                    .cloned()
                    .chain(file.rule.iter().cloned())
                    .collect();
                if let Some(r) = all_rules.get(ridx) {
                    if !r.fix_command.trim().is_empty() {
                        let cmd = r.fix_command.replace("{ip}", ip);
                        append_app_log(
                            data_dir,
                            "audit",
                            "INFO",
                            &format!("{ip}: действие {action}"),
                        );
                        let res = session.exec(&cmd, Some(Duration::from_secs(30))).await;
                        session.disconnect().await;
                        return match res {
                            Ok(out) if out.exit_code == 0 => Ok(format!(
                                "{action}: выполнено ({})",
                                String::from_utf8_lossy(&out.stdout).trim()
                            )),
                            Ok(out) => Err(format!(
                                "{action}: код {} ({})",
                                out.exit_code,
                                String::from_utf8_lossy(&out.stderr).trim()
                            )),
                            Err(e) => Err(format!("{action}: ошибка {e}")),
                        };
                    }
                }
            }
        }
        session.disconnect().await;
        return Err(format!("Неизвестное toml-действие: {action}"));
    }
    let (cmd, timeout_secs, ignore_dc) = match action {
        "restart" => ("cash restart".to_string(), 60, false),
        "reboot" => ("cash reboot".to_string(), 10, true),
        "fix_dns" => (
            "PSQL=$(command -v psql 2>/dev/null || ls /usr/local/bin/psql /usr/bin/psql /usr/local/pgsql/bin/psql /opt/postgresql/*/bin/psql 2>/dev/null | head -1); \"$PSQL\" -U postgres -d catalog -t -A -c \"BEGIN; UPDATE sales_management_properties SET property_value = '77.88.8.8' WHERE property_key = 'DNS1'; UPDATE sales_management_properties SET property_value = '192.168.0.254' WHERE property_key = 'DNS2'; COMMIT;\"".to_string(),
            30,
            false,
        ),
        "fix_drawer_close" => (
            "PSQL=$(command -v psql 2>/dev/null || ls /usr/local/bin/psql /usr/bin/psql /usr/local/pgsql/bin/psql /opt/postgresql/*/bin/psql 2>/dev/null | head -1); \"$PSQL\" -U postgres -d catalog -t -A -c \"UPDATE sales_management_properties SET property_value = 'false' WHERE property_key = 'retailOnlyDrawerClose';\"".to_string(),
            30,
            false,
        ),
        other => {
            session.disconnect().await;
            return Err(format!("Неизвестное действие: {other}"));
        }
    };

    append_app_log(data_dir, "audit", "INFO", &format!("{ip}: действие {action}"));
    let res = session.exec(&cmd, Some(Duration::from_secs(timeout_secs))).await;
    session.disconnect().await;

    match res {
        Ok(out) if out.exit_code == 0 => Ok(format!("{action}: выполнено ({})", String::from_utf8_lossy(&out.stdout).trim())),
        Ok(out) => Err(format!("{action}: код {} ({})", out.exit_code, String::from_utf8_lossy(&out.stderr).trim())),
        Err(e) if ignore_dc => Ok(format!("{action}: команда отправлена ({e})")),
        Err(e) => Err(format!("{action}: ошибка {e}")),
    }
}


#[derive(Serialize)]
pub struct UserCommandDto {
    pub id: String,
    pub description: String,
    pub requires_confirmation: bool,
    pub prompt_label: Option<String>,
    pub cash_types: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct TomlCmdFile {
    command: TomlCmdMeta,
    #[serde(default)]
    steps: Vec<TomlStep>,
}

#[derive(Serialize, Deserialize)]
struct TomlCmdMeta {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    requires_confirmation: bool,
}

#[derive(Serialize, Deserialize)]
struct TomlStep {
    command: String,
}

#[derive(Deserialize)]
struct JsonCmdFile {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    requires_confirmation: bool,
    #[serde(default)]
    commands: Vec<String>,
}

pub fn list_user_commands(app_root: &Path) -> Vec<UserCommandDto> {
    let dir = app_root.join("commands");
    let mut out = Vec::new();
    out.push(UserCommandDto {
        id: "native:find_cashier".into(),
        description: "Найти кассира (по табельному номеру)".into(),
        requires_confirmation: false,
        prompt_label: Some("Введите табельный номер кассира:".into()),
        cash_types: vec![],
    });
    out.push(UserCommandDto {
        id: "native:fix_fito".into(),
        description: "Поправить FITO (макс. разрешение экрана)".into(),
        requires_confirmation: true,
        prompt_label: None,
        cash_types: vec!["pos".into()],
    });
    out.push(UserCommandDto {
        id: "native:delete_stuck_receipt".into(),
        description: "Удалить зависший чек (БД cash)".into(),
        requires_confirmation: false,
        prompt_label: None,
        cash_types: vec![],
    });
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let id = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if ext == "toml" {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = toml::from_str::<TomlCmdFile>(&raw) {
                    let desc = if parsed.command.description.is_empty() {
                        parsed.command.name
                    } else {
                        parsed.command.description
                    };
                    out.push(UserCommandDto {
                        id,
                        description: desc,
                        requires_confirmation: parsed.command.requires_confirmation,
                        prompt_label: None,
                        cash_types: vec![],
                    });
                }
            }
        } else if ext == "json" {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = serde_json::from_str::<JsonCmdFile>(&raw) {
                    let desc = if parsed.description.is_empty() {
                        parsed.name
                    } else {
                        parsed.description
                    };
                    out.push(UserCommandDto {
                        id,
                        description: desc,
                        requires_confirmation: parsed.requires_confirmation,
                        prompt_label: None,
                        cash_types: vec![],
                    });
                }
            }
        }
    }
    out
}

pub async fn run_user_command(
    ip: &str,
    cmd_file: &str,
    user_input: Option<String>,
    cash_type: Option<String>,
    app_root: &Path,
    data_dir: &Path,
) -> Result<String, String> {
    match cmd_file {
        "native:find_cashier" => {
            return native_find_cashier(ip, user_input.as_deref().unwrap_or(""), cash_type.as_deref().unwrap_or(""), data_dir).await;
        }
        "native:fix_fito" => {
            return native_fix_fito(ip, cash_type.as_deref().unwrap_or(""), data_dir).await;
        }
        "native:delete_stuck_receipt" => {
            return native_delete_stuck_receipt(ip, user_input.as_deref(), data_dir).await;
        }
        _ => {}
    }
    let path = app_root.join("commands").join(cmd_file);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let raw = std::fs::read_to_string(&path).map_err(|e| format!("Чтение команды: {e}"))?;
    let steps: Vec<String> = if ext == "toml" {
        let parsed: TomlCmdFile = toml::from_str(&raw).map_err(|e| format!("TOML: {e}"))?;
        parsed.steps.into_iter().map(|s| s.command).collect()
    } else if ext == "json" {
        let parsed: JsonCmdFile = serde_json::from_str(&raw).map_err(|e| format!("JSON: {e}"))?;
        parsed.commands
    } else {
        return Err("Неподдерживаемый формат команды".into());
    };
    if steps.is_empty() {
        return Err("В команде нет шагов".into());
    }
    let session = connect_ssh(ip, data_dir).await?;
    let mut output = Vec::new();
    for step in steps {
        let res = session.exec(&step, Some(Duration::from_secs(30))).await;
        match res {
            Ok(out) => {
                let so = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let se = String::from_utf8_lossy(&out.stderr).trim().to_string();
                output.push(format!("$ {step}
{so}{}", if se.is_empty() { String::new() } else { format!("
[stderr] {se}") }));
                if out.exit_code != 0 {
                    session.disconnect().await;
                    return Err(format!("Код {}:
{}", out.exit_code, output.join("

")));
                }
            }
            Err(e) => {
                session.disconnect().await;
                return Err(format!("Ошибка SSH: {e}"));
            }
        }
    }
    session.disconnect().await;
    Ok(output.join("

"))
}


async fn native_find_cashier(
    ip: &str,
    raw_num: &str,
    cash_type: &str,
    data_dir: &Path,
) -> Result<String, String> {
    let tab_num = raw_num.trim();
    if tab_num.is_empty() {
        return Ok("Отменено".into());
    }
    if !tab_num.chars().all(|c| c.is_ascii_digit()) {
        return Err("Табельный номер должен содержать только цифры".into());
    }
    let db_name = if cash_type.eq_ignore_ascii_case("sco3") {
        "sco_v3"
    } else {
        "user"
    };
    let db = crate::db_ops::open_db(ip, db_name, data_dir).await?;
    let params: [Option<String>; 1] = [Some(tab_num.to_string())];
    let res = db
        .query_full(
            "SELECT COUNT(*)::bigint AS cnt FROM public.us_user WHERE tab_num = $1::text",
            &params,
        )
        .await
        .map_err(|e| format!("Ошибка запроса к БД ({db_name}): {e}"))?;
    let cnt = res
        .rows
        .first()
        .and_then(|r| r.first())
        .and_then(crate::db_ops::format_cell)
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    append_app_log(data_dir, "audit", "INFO", &format!("{ip}: поиск кассира {tab_num} -> {cnt}"));
    if cnt > 0 {
        Ok(format!("Кассир с табельным номером {tab_num} найден в БД {db_name} (записей: {cnt})"))
    } else {
        Ok(format!("Кассир с табельным номером {tab_num} не найден в БД {db_name}"))
    }
}

async fn native_fix_fito(ip: &str, cash_type: &str, data_dir: &Path) -> Result<String, String> {
    if !cash_type.is_empty()
        && !cash_type.eq_ignore_ascii_case("pos")
        && !cash_type.eq_ignore_ascii_case("unknown")
    {
        return Err(format!("Команда только для POS-терминалов (текущий тип: {cash_type})"));
    }
    let session = connect_ssh(ip, data_dir).await?;
    let mut lines = vec!["Остановка кассы (cash stop)...".to_string()];
    if let Err(e) = session.exec("cash stop", Some(Duration::from_secs(20))).await {
        session.disconnect().await;
        return Err(format!("Не удалось остановить кассу: {e}"));
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    lines.push("Касса остановлена".into());

    let xr = match session
        .exec("export DISPLAY=:0 && xrandr", Some(Duration::from_secs(10)))
        .await
    {
        Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
        Err(e) => {
            session.disconnect().await;
            return Err(format!("{}\nОшибка xrandr: {e}", lines.join("\n")));
        }
    };

    let mut current_output: Option<String> = None;
    let mut best: Option<(u64, String, String, String)> = None;
    for line in xr.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            if let Some(idx) = line.find(" connected") {
                current_output = Some(line[..idx].trim().to_string());
            } else {
                current_output = None;
            }
            continue;
        }
        let Some(ref out_name) = current_output else { continue };
        let mut parts = line.split_whitespace();
        let Some(res_str) = parts.next() else { continue };
        let Some((ws, hs)) = res_str.split_once('x') else { continue };
        let (Ok(w), Ok(h)) = (ws.parse::<u64>(), hs.parse::<u64>()) else { continue };
        for rate_raw in parts {
            let clean = rate_raw.trim_end_matches(['*', '+']);
            if let Ok(rate) = clean.parse::<f64>() {
                if rate >= 50.0 {
                    let area = w * h;
                    if best.as_ref().is_none_or(|b| area > b.0) {
                        best = Some((
                            area,
                            res_str.to_string(),
                            format!("{rate:.2}"),
                            out_name.clone(),
                        ));
                    }
                }
                break;
            }
        }
    }

    let Some((_, res, rate, out)) = best else {
        session.disconnect().await;
        return Err(format!(
            "{}\nНе найдено подходящее разрешение (>= 50 Hz)",
            lines.join("\n")
        ));
    };

    lines.push(format!("Монитор: {out}, выбрано: {res} @ {rate} Hz"));
    let apply_cmd = format!("DISPLAY=:0 xrandr --output {out} --mode {res} --rate {rate}");
    let apply_res = session.exec(&apply_cmd, Some(Duration::from_secs(10))).await;
    session.disconnect().await;

    match apply_res {
        Ok(o) if o.exit_code == 0 => {
            append_app_log(
                data_dir,
                "audit",
                "INFO",
                &format!("{ip}: Поправить FITO -> {out} {res}@{rate}"),
            );
            lines.push(format!(
                "Применено разрешение {res} @ {rate} Hz (действует до перезагрузки)."
            ));
            Ok(lines.join("\n"))
        }
        Ok(o) => Err(format!(
            "{}\nОшибка применения: {}",
            lines.join("\n"),
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(format!("{}\nОшибка SSH: {e}", lines.join("\n"))),
    }
}

async fn native_delete_stuck_receipt(
    ip: &str,
    user_input: Option<&str>,
    data_dir: &Path,
) -> Result<String, String> {
    let db = crate::db_ops::open_db(ip, "cash", data_dir).await?;
    if let Some(confirm_id_str) = user_input.and_then(|s| s.strip_prefix("CONFIRM_DELETE:")) {
        let id: i64 = confirm_id_str
            .trim()
            .parse()
            .map_err(|_| "Некорректный ID чека".to_string())?;
        let del = db
            .query_full(
                "DELETE FROM public.ch_purchase WHERE id = $1 AND datecommit IS NULL",
                &[Some(id.to_string())],
            )
            .await
            .map_err(|e| format!("Ошибка удаления чека {id}: {e}"))?;
        append_app_log(
            data_dir,
            "audit",
            "INFO",
            &format!("{ip}: удалён зависший чек ID {id}"),
        );
        return Ok(format!(
            "Зависший чек ID {id} удалён (затронуто строк: {}).",
            del.affected
        ));
    }

    let res = db
        .query_full(
            "SELECT * FROM public.ch_purchase ORDER BY id DESC LIMIT 1",
            &[],
        )
        .await
        .map_err(|e| format!("Ошибка чтения ch_purchase: {e}"))?;
    let Some(row) = res.rows.first() else {
        return Ok("Таблица ch_purchase пуста".into());
    };

    let mut id_val = String::new();
    let mut datecommit: Option<String> = None;
    let mut details = Vec::new();
    for (idx, col) in res.columns.iter().enumerate() {
        let val = row.get(idx).and_then(crate::db_ops::format_cell);
        if col == "id" {
            id_val = val.clone().unwrap_or_default();
        }
        if col == "datecommit" {
            datecommit = val.clone();
        }
        details.push(format!(
            "  {col:<28} {}",
            val.as_deref().unwrap_or("-")
        ));
    }

    if let Some(dc) = datecommit {
        return Ok(format!(
            "Зависших чеков не найдено.\nПоследний чек ID {id_val} закрыт: {dc}"
        ));
    }

    Ok(format!(
        "NEED_CONFIRM:{id_val}\nНайден зависший чек ID {id_val}:\n{}",
        details.join("\n")
    ))
}

pub fn launch_terminal(
    ip: &str,
    theme: Option<&str>,
    app_root: &Path,
    data_dir: &Path,
) -> Result<String, String> {
    let prog = load_programs_cfg(data_dir);
    let ext = prog.ssh_client_path.trim();
    if !ext.is_empty() && Path::new(ext).is_file() {
        let (cfg, passwords) = load_conn_cfg(data_dir);
        let pw = passwords.first().cloned().unwrap_or_default();
        let mut cmd = std::process::Command::new(ext);
        let low = ext.to_ascii_lowercase();
        if low.contains("kitty") || low.contains("putty") {
            cmd.args(["-ssh", &format!("{}@{}", cfg.ssh_login, ip), "-P", &cfg.ssh_port.to_string()]);
            if !pw.is_empty() {
                cmd.args(["-pw", &pw]);
            }
            if let Some(fp) = kitty_hostkey_arg(ip, cfg.ssh_port, data_dir) {
                cmd.args(["-hostkey", &fp]);
            }
        } else {
            cmd.args([&format!("{}@{}", cfg.ssh_login, ip), "-p", &cfg.ssh_port.to_string()]);
        }
        spawn_no_window(&mut cmd)
            .map_err(|e| format!("Не удалось запустить внешний SSH-клиент: {e}"))?;
        return Ok(format!("{ip}: открыт внешний SSH-клиент"));
    }

    let exe_name = if cfg!(windows) { "cc-termui.exe" } else { "cc-termui" };
    let mut candidates = Vec::new();
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            candidates.push(dir.join(exe_name));
        }
    }
    candidates.push(app_root.join("bin").join(exe_name));
    candidates.push(app_root.join(exe_name));
    candidates.push(app_root.join("native").join("target").join("release").join(exe_name));
    candidates.push(app_root.join("native").join("target").join("debug").join(exe_name));

    let bin = candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            "Не найден cc-termui. Соберите его командой: cargo build --release -p cc-termui --manifest-path native/Cargo.toml".to_string()
        })?;

    let (cfg, passwords) = load_conn_cfg(data_dir);
    let pw_json = serde_json::to_string(&passwords).unwrap_or_else(|_| "[]".to_string());
    let first_pw = passwords.first().cloned().unwrap_or_default();
    let known_hosts = data_dir.join("known_hosts");

    let mut cmd = std::process::Command::new(&bin);
    cmd.env("TERMUI_HOST", ip)
        .env("TERMUI_PORT", cfg.ssh_port.to_string())
        .env("TERMUI_LOGIN", &cfg.ssh_login)
        .env("TERMUI_PASS", &first_pw)
        .env("TERMUI_PASSWORDS_JSON", &pw_json)
        .env("TERMUI_KNOWN_HOSTS", &known_hosts)
        .env("TERMUI_THEME", theme.unwrap_or("vice-dark"));
    spawn_no_window(&mut cmd)
        .map_err(|e| format!("Не удалось запустить терминал: {e}"))?;

    Ok(format!("{ip}: открыт терминал"))
}


pub fn open_folder_in_explorer(dir: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(dir).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

fn kitty_hostkey_arg(ip: &str, port: u16, data_dir: &Path) -> Option<String> {
    let expr = if port == 22 { ip.to_string() } else { format!("[{ip}]:{port}") };
    let text = std::fs::read_to_string(data_dir.join("known_hosts")).ok()?;
    let line = text
        .lines()
        .find(|l| l.split_whitespace().next() == Some(expr.as_str()))?;
    let key = line.splitn(3, ' ').nth(1)?.to_string() + " " + line.splitn(3, ' ').nth(2)?;
    Some(cc_ssh::fingerprint_of_openssh(&key))
}

fn winscp_hostkey_arg(ip: &str, port: u16, data_dir: &Path) -> Option<String> {
    let expr = if port == 22 { ip.to_string() } else { format!("[{ip}]:{port}") };
    let text = std::fs::read_to_string(data_dir.join("known_hosts")).ok()?;
    let line = text.lines().find(|l| l.split_whitespace().next() == Some(expr.as_str()))?;
    let key = line.splitn(3, ' ').nth(1)?.to_string() + " " + line.splitn(3, ' ').nth(2)?;
    Some(format!("-hostkey={}", cc_ssh::winscp_fingerprint_of_openssh(&key)))
}

fn winscp_url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

static FILE_PROTO_CACHE: OnceLock<std::sync::Mutex<HashMap<String, String>>> = OnceLock::new();

/// TinyCore не имеет sftp-сервера — WinSCP там работает только по SCP.
/// Определяем один раз на IP по наличию /etc/sysconfig/tcedir и кэшируем.
async fn detect_winscp_proto(ip: &str, data_dir: &Path) -> String {
    let cache = FILE_PROTO_CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(p) = map.get(ip) {
            return p.clone();
        }
    }
    let proto = match connect_ssh(ip, data_dir).await {
        Ok(session) => {
            let probe = session
                .exec(
                    "test -e /etc/sysconfig/tcedir; echo TCDIR_RC=$?",
                    Some(Duration::from_secs(8)),
                )
                .await;
            let out = probe
                .as_ref()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            session.disconnect().await;
            if out.lines().any(|l| l.trim() == "TCDIR_RC=0") {
                "scp".to_string()
            } else {
                "sftp".to_string()
            }
        }
        Err(_) => "sftp".to_string(),
    };
    if let Ok(mut map) = cache.lock() {
        map.insert(ip.to_string(), proto.clone());
    }
    proto
}

pub async fn launch_file_manager(
    ip: &str,
    theme: Option<&str>,
    app_root: &Path,
    data_dir: &Path,
) -> Result<String, String> {
    let prog = load_programs_cfg(data_dir);
    let ext = prog.winscp_path.trim();
    if !ext.is_empty() && Path::new(&ext).is_file() {
        let (cfg, passwords) = load_conn_cfg(data_dir);
        let pw = passwords.first().cloned().unwrap_or_default();
        let start = prog.file_manager_start_dir.trim();
        let proto = detect_winscp_proto(ip, data_dir).await;
        let url = if pw.is_empty() {
            format!("{}://{}@{}:{}{}", proto, cfg.ssh_login, ip, cfg.ssh_port, start)
        } else {
            format!(
                "{}://{}:{}@{}:{}{}",
                proto,
                winscp_url_encode(&cfg.ssh_login),
                winscp_url_encode(&pw),
                ip,
                cfg.ssh_port,
                start
            )
        };
        std::process::Command::new(ext)
            .arg("/browse")
            .args(winscp_hostkey_arg(ip, cfg.ssh_port, data_dir))
            .arg(&url)
            .spawn()
            .map_err(|e| format!("Не удалось запустить WinSCP: {e}"))?;
        return Ok(format!("{ip}: открыт WinSCP ({proto})"));
    }

    let exe_name = if cfg!(windows) { "cc-files.exe" } else { "cc-files" };
    let mut candidates = Vec::new();
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            candidates.push(dir.join(exe_name));
        }
    }
    candidates.push(app_root.join("bin").join(exe_name));
    candidates.push(app_root.join(exe_name));
    candidates.push(app_root.join("native").join("target").join("release").join(exe_name));
    candidates.push(app_root.join("native").join("target").join("debug").join(exe_name));

    let bin = candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            "Не найден cc-files. Соберите его командой: cargo build --release -p cc-files --manifest-path native/Cargo.toml".to_string()
        })?;

    let (cfg, passwords) = load_conn_cfg(data_dir);
    let first_pw = passwords.first().cloned().unwrap_or_default();
    let files_data_dir = data_dir.join("files");

    let mut cmd = std::process::Command::new(&bin);
    cmd
        .env("CC_FILES_DATA_DIR", &files_data_dir)
        .env("CC_FILES_THEME", theme.unwrap_or("vice-dark"))
        .env("CC_FILES_HOST", ip)
        .env("CC_FILES_PORT", cfg.ssh_port.to_string())
        .env("CC_FILES_LOGIN", &cfg.ssh_login)
        .env("CC_FILES_PASS", &first_pw)
        .env("CC_FILES_START_DIR", &prog.file_manager_start_dir);
    spawn_no_window(&mut cmd)
        .map_err(|e| format!("Не удалось запустить файловый менеджер: {e}"))?;

    Ok(format!("{ip}: открыт файловый менеджер"))
}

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
    // Howard Hinnant civil_from_days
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

fn human_size(bytes: u64) -> String {
    let units = ["Б", "КБ", "МБ", "ГБ", "ТБ"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < units.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} {}", units[u])
    } else {
        format!("{v:.1} {}", units[u])
    }
}

#[derive(Clone, Serialize)]
pub struct LogsProgressPayload {
    pub ip: String,
    pub stage: String,
    pub percent: u8,
    pub active: bool,
}

fn emit_logs_progress(app: &tauri::AppHandle, ip: &str, stage: impl Into<String>, percent: u8, active: bool) {
    use tauri::Emitter;
    let _ = app.emit(
        "logs-progress",
        LogsProgressPayload {
            ip: ip.to_string(),
            stage: stage.into(),
            percent,
            active,
        },
    );
}

pub async fn collect_cash_logs(app: &tauri::AppHandle, ip: &str, data_dir: &Path) -> Result<String, String> {
    const REMOTE_ARCHIVE: &str = "/home/tc/storage/logs-cash.tar.gz";
    const MAX_BYTES: u64 = 512 * 1024 * 1024;
    const SOURCES: &[&str] = &[
        "/home/tc/storage/crystal-cash/logs",
        "/home/tc/storage/comproxy/logs",
        "/home/tc/storage/crystal-cash/modules/fiscalPrinter/templates",
        "/home/tc/storage/crystal-cash/config",
        "/home/tc/storage/status.txt",
    ];

    emit_logs_progress(app, ip, format!("{ip}: подключение по SSH..."), 5, true);
    let session = match connect_ssh(ip, data_dir).await {
        Ok(s) => s,
        Err(e) => {
            emit_logs_progress(app, ip, "", 0, false);
            return Err(e);
        }
    };

    emit_logs_progress(app, ip, format!("{ip}: упаковка логов на кассе..."), 18, true);
    let joined = SOURCES
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" ");
    let tar_cmd = format!(
        "rm -f '{REMOTE_ARCHIVE}'; tar -czf '{REMOTE_ARCHIVE}' {joined} 2>/dev/null || true"
    );
    if let Err(e) = session.exec(&tar_cmd, Some(Duration::from_secs(120))).await {
        session.disconnect().await;
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!("{ip}: упаковка логов — {e}"));
    }

    let bytes = match session
        .exec(&format!("wc -c < '{REMOTE_ARCHIVE}' 2>/dev/null || echo 0"), Some(Duration::from_secs(15)))
        .await
    {
        Ok(out) => String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .unwrap_or(0),
        Err(e) => {
            session.disconnect().await;
            emit_logs_progress(app, ip, "", 0, false);
            return Err(format!("{ip}: проверка размера логов — {e}"));
        }
    };

    if bytes == 0 {
        let _ = session.exec(&format!("rm -f '{REMOTE_ARCHIVE}'"), Some(Duration::from_secs(10))).await;
        session.disconnect().await;
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!("{ip}: архив логов пуст или не создан"));
    }

    if bytes > MAX_BYTES {
        let _ = session.exec(&format!("rm -f '{REMOTE_ARCHIVE}'"), Some(Duration::from_secs(10))).await;
        session.disconnect().await;
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!(
            "{ip}: архив {} больше лимита 512 МБ",
            human_size(bytes)
        ));
    }

    let dir = data_dir.join("collected");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        session.disconnect().await;
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!("{ip}: создание папки логов — {e}"));
    }

    let final_name = format!("logs-cash_{ip}_{}.tar.gz", timestamp_label_utc());
    let target = dir.join(&final_name);
    let part = dir.join(format!("{final_name}.part"));

    let total_human = human_size(bytes);
    emit_logs_progress(app, ip, format!("{ip}: скачивание {total_human} (0%)..."), 25, true);

    let app_c = app.clone();
    let ip_c = ip.to_string();
    let part_c = part.clone();
    let total_h_c = total_human.clone();
    let poller = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tick.tick().await;
            let got = std::fs::metadata(&part_c).map(|m| m.len()).unwrap_or(0);
            if bytes > 0 {
                let dl_pct = ((got.saturating_mul(100)) / bytes).min(100) as u8;
                let bar_pct = 25 + ((dl_pct as u16 * 75) / 100) as u8;
                emit_logs_progress(
                    &app_c,
                    &ip_c,
                    format!("{ip_c}: скачивание {total_h_c} ({dl_pct}%)..."),
                    bar_pct,
                    true,
                );
            }
        }
    });

    let dl_res = session.scp_download(REMOTE_ARCHIVE, &part, false).await;
    poller.abort();

    if let Err(e) = dl_res {
        let _ = std::fs::remove_file(&part);
        let _ = session.exec(&format!("rm -f '{REMOTE_ARCHIVE}'"), Some(Duration::from_secs(10))).await;
        session.disconnect().await;
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!("{ip}: скачивание логов — {e}"));
    }

    let _ = session.exec(&format!("rm -f '{REMOTE_ARCHIVE}'"), Some(Duration::from_secs(10))).await;
    session.disconnect().await;

    if let Err(e) = std::fs::rename(&part, &target) {
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!("{ip}: сохранение архива — {e}"));
    }

    append_app_log(data_dir, "audit", "INFO", &format!("{ip}: собраны логи ({final_name}, {total_human})"));
    emit_logs_progress(app, ip, format!("{ip}: логи сохранены ({final_name}, {total_human})"), 100, false);
    open_folder_in_explorer(&dir);
    Ok(format!("{ip}: логи сохранены ({final_name}, {total_human})"))
}


// ── Расширенные настройки (4 раздела как в v3) ───────────────

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct ProgramsCfg {
    pub ssh_client_path: String,
    pub vnc_client_path: String,
    pub winscp_path: String,
    pub db_client_path: String,
    pub db_args_template: String,
    pub file_manager_start_dir: String,
    pub vnc_start_mode: String,
    pub vnc_default_depth: u8,
}

#[derive(Serialize)]
pub struct FullSettingsDto {
    pub ssh_login: String,
    pub ssh_port: u16,
    pub ssh_passwords: Vec<String>,
    pub db_login: String,
    pub db_port: u16,
    pub db_passwords: Vec<String>,
    pub timeout: f64,
    pub connect_timeout: f64,
    pub programs: ProgramsCfg,
    pub data_dir: String,
    pub soft_dir: String,
    pub wizard_completed: bool,
    pub settings_warning: Option<String>,
}

#[derive(Deserialize)]
pub struct FullSettingsSaveDto {
    pub ssh_login: String,
    pub ssh_port: u16,
    pub ssh_passwords: Vec<String>,
    pub db_login: String,
    pub db_port: u16,
    pub db_passwords: Vec<String>,
    pub timeout: f64,
    pub connect_timeout: f64,
    pub programs: ProgramsCfg,
}

fn decrypt_pw_list(data_dir: &Path, encrypted: &[serde_json::Value]) -> Vec<String> {
    let mut out = Vec::new();
    let ks_path = data_dir.join(".keystore");
    let Ok(raw) = std::fs::read(ks_path) else {
        return out;
    };
    let key_bytes = cc_crypto::dpapi_unprotect(&raw, ENTROPY).unwrap_or(raw);
    let Ok(key) = String::from_utf8(key_bytes) else {
        return out;
    };
    let Ok(f) = Fernet::new(&key) else {
        return out;
    };
    for v in encrypted {
        if let Some(tok) = v.as_str() {
            if let Ok(plain) = f.decrypt(tok) {
                if let Ok(p) = String::from_utf8(plain) {
                    if !p.is_empty() {
                        out.push(p);
                    }
                }
            }
        }
    }
    out
}

fn encrypt_pw_list(data_dir: &Path, passwords: Vec<String>) -> Result<Vec<String>, String> {
    let ks_path = data_dir.join(".keystore");
    let key = if ks_path.is_file() {
        let raw = std::fs::read(&ks_path).map_err(|e| e.to_string())?;
        let key_bytes = cc_crypto::dpapi_unprotect(&raw, ENTROPY).unwrap_or(raw);
        String::from_utf8(key_bytes).map_err(|e| e.to_string())?
    } else {
        let k = cc_crypto::fernet::generate_key();
        let blob = cc_crypto::dpapi_protect(k.as_bytes(), ENTROPY).map_err(|e| format!("{e:?}"))?;
        std::fs::write(&ks_path, blob).map_err(|e| e.to_string())?;
        k
    };
    let f = Fernet::new(&key).map_err(|e| format!("{e:?}"))?;
    Ok(passwords
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| f.encrypt(s.as_bytes()))
        .collect())
}

pub fn load_programs_cfg(data_dir: &Path) -> ProgramsCfg {
    let settings_path = data_dir.join("settings.json");
    let root: serde_json::Value = std::fs::read_to_string(settings_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let mut prog: ProgramsCfg = root
        .get("programs")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if prog.file_manager_start_dir.trim().is_empty() {
        prog.file_manager_start_dir = "/home/tc/storage/crystal-cash".to_string();
    }
    if prog.db_args_template.trim().is_empty() {
        prog.db_args_template = "-h {host} -p {db_port} -U {db_login}".to_string();
    }
    if prog.vnc_start_mode.trim().is_empty() {
        prog.vnc_start_mode = "window".to_string();
    }
    if prog.vnc_default_depth == 0 {
        prog.vnc_default_depth = 8;
    }
    prog
}

pub fn get_full_settings(app_root: &Path, data_dir: &Path) -> FullSettingsDto {
    let (root, settings_warning) = read_settings_root_safe(data_dir);
    let conn = root.get("connection");
    let ssh_login = conn
        .and_then(|c| c.get("ssh_login"))
        .and_then(|v| v.as_str())
        .unwrap_or("tc")
        .to_string();
    let ssh_port = conn
        .and_then(|c| c.get("ssh_port"))
        .and_then(|v| v.as_u64())
        .unwrap_or(22) as u16;
    let db_login = conn
        .and_then(|c| c.get("db_login"))
        .and_then(|v| v.as_str())
        .unwrap_or("postgres")
        .to_string();
    let db_port = conn
        .and_then(|c| c.get("db_port"))
        .and_then(|v| v.as_u64())
        .unwrap_or(5432) as u16;
    let timeout = conn
        .and_then(|c| c.get("timeout"))
        .and_then(|v| v.as_f64())
        .unwrap_or(15.0);
    let connect_timeout = conn
        .and_then(|c| c.get("connect_timeout"))
        .and_then(|v| v.as_f64())
        .unwrap_or(5.0);

    let ssh_enc = conn
        .and_then(|c| c.get("ssh_passwords_encrypted"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let db_enc = conn
        .and_then(|c| c.get("db_passwords_encrypted"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    FullSettingsDto {
        ssh_login,
        ssh_port,
        ssh_passwords: decrypt_pw_list(data_dir, &ssh_enc),
        db_login,
        db_port,
        db_passwords: decrypt_pw_list(data_dir, &db_enc),
        timeout,
        connect_timeout,
        programs: load_programs_cfg(data_dir),
        data_dir: data_dir.display().to_string(),
        soft_dir: app_root.join("soft").display().to_string(),
        wizard_completed: root.get("wizard_completed").and_then(|v| v.as_bool()).unwrap_or(false),
        settings_warning,
    }
}

pub fn save_full_settings(data_dir: &Path, dto: FullSettingsSaveDto) -> Result<(), String> {
    let ssh_enc = encrypt_pw_list(data_dir, dto.ssh_passwords)?;
    let db_enc = encrypt_pw_list(data_dir, dto.db_passwords)?;

    let settings_path = data_dir.join("settings.json");
    let (mut root, _) = read_settings_root_safe(data_dir);
    if !root.is_object() {
        root = serde_json::json!({});
    }
    {
        let conn = root
            .as_object_mut()
            .unwrap()
            .entry("connection")
            .or_insert_with(|| serde_json::json!({}));
        if let Some(obj) = conn.as_object_mut() {
            obj.insert("ssh_login".into(), serde_json::json!(dto.ssh_login.trim()));
            obj.insert("ssh_port".into(), serde_json::json!(dto.ssh_port));
            obj.insert("ssh_passwords_encrypted".into(), serde_json::json!(ssh_enc));
            obj.insert("db_login".into(), serde_json::json!(dto.db_login.trim()));
            obj.insert("db_port".into(), serde_json::json!(dto.db_port));
            obj.insert("db_passwords_encrypted".into(), serde_json::json!(db_enc));
            obj.insert("timeout".into(), serde_json::json!(dto.timeout.clamp(1.0, 120.0)));
            obj.insert("connect_timeout".into(), serde_json::json!(dto.connect_timeout.clamp(1.0, 60.0)));
        }
    }
    root.as_object_mut()
        .unwrap()
        .insert("programs".into(), serde_json::to_value(&dto.programs).map_err(|e| e.to_string())?);

    let body = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    atomic_write_file(&settings_path, body.as_bytes())
}

#[derive(Serialize)]
pub struct AutoFindSoftDto {
    pub soft_dir: String,
    pub ssh_client_path: Option<String>,
    pub vnc_client_path: Option<String>,
    pub winscp_path: Option<String>,
    pub db_client_path: Option<String>,
    pub found_count: usize,
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<std::path::PathBuf>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_files_recursive(&p, out, depth + 1);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn match_candidate(files: &[std::path::PathBuf], exact_names: &[&str], contains: &[&str]) -> Option<String> {
    for target in exact_names {
        if let Some(p) = files.iter().find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case(target))
                .unwrap_or(false)
        }) {
            return Some(p.display().to_string());
        }
    }
    for sub in contains {
        if let Some(p) = files.iter().find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| {
                    let low = n.to_ascii_lowercase();
                    low.contains(sub) && (!cfg!(windows) || low.ends_with(".exe"))
                })
                .unwrap_or(false)
        }) {
            return Some(p.display().to_string());
        }
    }
    None
}

pub fn auto_find_soft(app_root: &Path) -> AutoFindSoftDto {
    let soft_dir = app_root.join("soft");
    let _ = std::fs::create_dir_all(&soft_dir);
    let mut files = Vec::new();
    collect_files_recursive(&soft_dir, &mut files, 0);
    files.sort();

    let ssh_client_path = match_candidate(
        &files,
        &["kitty.exe", "kitty_portable.exe", "putty.exe", "kitty", "putty"],
        &["kitty", "putty"],
    );
    let vnc_client_path = match_candidate(
        &files,
        &["vncviewer_new.exe", "vncviewer.exe", "tvnviewer.exe", "vncviewer"],
        &["vncviewer", "tvnviewer", "tightvnc"],
    );
    let winscp_path = match_candidate(
        &files,
        &["WinSCP.exe", "winscp.exe", "winscp"],
        &["winscp"],
    );
    let db_client_path = match_candidate(
        &files,
        &["pgAdmin4.exe", "dbeaver.exe", "heidisql.exe", "psql.exe"],
        &["pgadmin", "dbeaver", "heidisql", "psql"],
    );

    let found_count = [&ssh_client_path, &vnc_client_path, &winscp_path, &db_client_path]
        .iter()
        .filter(|x| x.is_some())
        .count();

    AutoFindSoftDto {
        soft_dir: soft_dir.display().to_string(),
        ssh_client_path,
        vnc_client_path,
        winscp_path,
        db_client_path,
        found_count,
    }
}

pub fn browse_executable_file(app_root: &Path) -> Result<Option<String>, String> {
    let initial = app_root.join("soft");
    let init_str = initial.display().to_string();
    #[cfg(windows)]
    {
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms;              $d = New-Object System.Windows.Forms.OpenFileDialog;              $d.Filter = 'Программы (*.exe)|*.exe|Все файлы (*.*)|*.*';              if (Test-Path '{}') {{ $d.InitialDirectory = '{}' }};              if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ Write-Output $d.FileName }}",
            init_str.replace('\u{27}', "''"),
            init_str.replace('\u{27}', "''"),
        );
        let mut ps = std::process::Command::new("powershell");
        ps.args(["-NoProfile", "-STA", "-Command", &script]);
        let out = spawn_no_window(&mut ps)
            .map_err(|e| format!("Ошибка выбора файла: {e}"))?
            .wait_with_output()
            .map_err(|e| format!("Ошибка выбора файла: {e}"))?;
        let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if chosen.is_empty() {
            return Ok(None);
        }
        return Ok(Some(chosen));
    }
    #[cfg(not(windows))]
    {
        let _ = init_str;
        Ok(None)
    }
}

pub fn clear_logs_dir(data_dir: &Path) -> Result<usize, String> {
    let mut removed = 0usize;
    for sub in ["logs", "collected"] {
        let dir = data_dir.join(sub);
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_file() && std::fs::remove_file(&p).is_ok() {
                    removed += 1;
                }
            }
        }
    }
    Ok(removed)
}


// ── Виртуальная клавиатура POS (xdotool по SSH) ──────────────

const KB_LAYOUTS: &[(&str, usize, usize, &str)] = &[
    ("csi_hengyu_s84e", 7, 12, "CSI Hengyu S84E"),
    ("vioteh_kb66", 6, 11, "Vioteh KB66"),
    ("hengyu_s78d", 6, 13, "Hengyu S78D"),
    ("hengyu_s78a", 6, 13, "Hengyu S78A"),
];

const KB_ALIASES: &[(&str, &str)] = &[
    ("csikeys84", "csi_hengyu_s84e"),
    ("csikeys84e", "csi_hengyu_s84e"),
    ("s84e", "csi_hengyu_s84e"),
    ("s84", "csi_hengyu_s84e"),
    ("hengyus84", "csi_hengyu_s84e"),
    ("kb66", "vioteh_kb66"),
    ("vioteh", "vioteh_kb66"),
    ("s78d", "hengyu_s78d"),
    ("s78", "hengyu_s78d"),
    ("s78a", "hengyu_s78a"),
    ("hengyus78a", "hengyu_s78a"),
];

const BUILTIN_S84E_JSON: &str = include_str!("../../frontend/keyboard_layouts/csi_hengyu_s84e.json");
const BUILTIN_S78A_JSON: &str = include_str!("../../frontend/keyboard_layouts/hengyu_s78a.json");

#[derive(Serialize, Deserialize, Clone)]
pub struct KeyBtnDto {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub action: String,
}

#[derive(Serialize)]
pub struct KbModelInfoDto {
    pub stem: String,
    pub rows: usize,
    pub cols: usize,
    pub display_name: String,
}

#[derive(Serialize)]
pub struct KbLayoutDto {
    pub stem: String,
    pub rows: usize,
    pub cols: usize,
    pub display_name: String,
    pub buttons: Vec<KeyBtnDto>,
    pub models: Vec<KbModelInfoDto>,
}

fn kb_normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn kb_find_stem(model: &str) -> &'static str {
    if !model.is_empty() {
        let norm = kb_normalize(model);
        if let Some((_, stem)) = KB_ALIASES
            .iter()
            .filter(|(frag, _)| norm.contains(frag))
            .max_by_key(|(frag, _)| frag.len())
        {
            return stem;
        }
        for (stem, _, _, _) in KB_LAYOUTS {
            let clean = kb_normalize(stem);
            if norm == clean || clean.contains(&norm) || norm.contains(&clean) {
                return stem;
            }
        }
    }
    "csi_hengyu_s84e"
}

fn kb_meta(stem: &str) -> (&'static str, usize, usize, &'static str) {
    KB_LAYOUTS
        .iter()
        .find(|(s, _, _, _)| *s == stem)
        .copied()
        .unwrap_or(("csi_hengyu_s84e", 7, 12, "CSI Hengyu S84E"))
}

pub fn kb_load_layout(data_dir: &Path, stem: &str) -> KbLayoutDto {
    let (resolved_stem, rows, cols, display_name) = kb_meta(stem);
    let custom_path = data_dir.join("keyboard_layouts").join(format!("{resolved_stem}.json"));
    let mut buttons: Option<Vec<KeyBtnDto>> = std::fs::read_to_string(&custom_path)
        .ok()
        .and_then(|txt| serde_json::from_str(&txt).ok());

    if buttons.is_none() {
        let builtin = match resolved_stem {
            "csi_hengyu_s84e" => Some(BUILTIN_S84E_JSON),
            "hengyu_s78a" => Some(BUILTIN_S78A_JSON),
            _ => None,
        };
        buttons = builtin.and_then(|txt| serde_json::from_str(txt).ok());
    }

    let mut btns = buttons.unwrap_or_else(|| {
        (0..rows * cols)
            .map(|i| KeyBtnDto {
                name: format!("btn_{i}"),
                text: String::new(),
                action: String::new(),
            })
            .collect()
    });
    if btns.len() < rows * cols {
        for i in btns.len()..(rows * cols) {
            btns.push(KeyBtnDto {
                name: format!("btn_{i}"),
                text: String::new(),
                action: String::new(),
            });
        }
    }

    let models = KB_LAYOUTS
        .iter()
        .map(|(st, r, c, dn)| KbModelInfoDto {
            stem: (*st).to_string(),
            rows: *r,
            cols: *c,
            display_name: (*dn).to_string(),
        })
        .collect();

    KbLayoutDto {
        stem: resolved_stem.to_string(),
        rows,
        cols,
        display_name: display_name.to_string(),
        buttons: btns,
        models,
    }
}

pub fn kb_get_layouts(data_dir: &Path, model_hint: Option<&str>) -> KbLayoutDto {
    let stem = kb_find_stem(model_hint.unwrap_or(""));
    kb_load_layout(data_dir, stem)
}

pub fn kb_save_layout(data_dir: &Path, stem: &str, buttons: Vec<KeyBtnDto>) -> Result<(), String> {
    let (resolved_stem, _, _, _) = kb_meta(stem);
    let dir = data_dir.join("keyboard_layouts");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{resolved_stem}.json"));
    let body = serde_json::to_string_pretty(&buttons).map_err(|e| e.to_string())?;
    std::fs::write(path, body).map_err(|e| e.to_string())
}

fn xdotool_key(name: &str) -> String {
    match name {
        "Space" => "space".into(),
        "Backspace" => "BackSpace".into(),
        "Tab" => "Tab".into(),
        "Enter" => "Return".into(),
        "Esc" => "Escape".into(),
        "Delete" => "Delete".into(),
        "Insert" => "Insert".into(),
        "Home" => "Home".into(),
        "End" => "End".into(),
        "PageUp" => "Page_Up".into(),
        "PageDown" => "Page_Down".into(),
        "Up" => "Up".into(),
        "Down" => "Down".into(),
        "Left" => "Left".into(),
        "Right" => "Right".into(),
        "Num+" => "KP_Add".into(),
        "Num-" => "KP_Subtract".into(),
        "Num*" => "KP_Multiply".into(),
        "Num/" => "KP_Divide".into(),
        "NumEnter" => "KP_Enter".into(),
        "[" => "bracketleft".into(),
        "]" => "bracketright".into(),
        "{" => "braceleft".into(),
        "}" => "braceright".into(),
        "=" => "equal".into(),
        "+" => "plus".into(),
        "-" => "minus".into(),
        "_" => "underscore".into(),
        ";" => "semicolon".into(),
        ":" => "colon".into(),
        "'" => "apostrophe".into(),
        "\"" => "quotedbl".into(),
        "`" => "grave".into(),
        "~" => "asciitilde".into(),
        "\\" => "backslash".into(),
        "|" => "bar".into(),
        "," => "comma".into(),
        "." => "period".into(),
        "/" => "slash".into(),
        "<" => "less".into(),
        ">" => "greater".into(),
        "?" => "question".into(),
        "!" => "exclam".into(),
        "@" => "at".into(),
        "#" => "numbersign".into(),
        "$" => "dollar".into(),
        "%" => "percent".into(),
        "^" => "asciicircum".into(),
        "&" => "ampersand".into(),
        "*" => "asterisk".into(),
        "(" => "parenleft".into(),
        ")" => "parenright".into(),
        other => other.to_string(),
    }
}

fn build_xdotool_cmd(key_seq: &str) -> Option<String> {
    if key_seq.trim().is_empty() {
        return None;
    }
    let mut modifiers = Vec::new();
    let mut main_key = None;
    for part in key_seq.split('+') {
        match part.trim() {
            "Ctrl" => modifiers.push("Control"),
            "Alt" => modifiers.push("Alt"),
            "Shift" => modifiers.push("Shift"),
            "Win" => modifiers.push("Super"),
            p => main_key = Some(xdotool_key(p)),
        }
    }
    let main_key = main_key?;
    let mut parts: Vec<&str> = modifiers;
    parts.push(&main_key);
    Some(format!(
        "DISPLAY=:0 xdotool key --clearmodifiers {}",
        parts.join("+")
    ))
}

pub async fn kb_send_key(ip: &str, action: &str, data_dir: &Path) -> Result<String, String> {
    let cmd = build_xdotool_cmd(action)
        .ok_or_else(|| "Пустое или некорректное действие клавиши".to_string())?;
    let session = connect_ssh(ip, data_dir).await?;
    let res = session.exec(&cmd, Some(Duration::from_secs(10))).await;
    session.disconnect().await;
    match res {
        Ok(out) if out.exit_code == 0 => {
            append_app_log(data_dir, "audit", "INFO", &format!("{ip}: клавиатура -> {action}"));
            Ok(format!("{ip}: отправлено {action}"))
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(format!("{ip}: xdotool код {} ({err})", out.exit_code))
        }
        Err(e) => Err(format!("{ip}: ошибка отправки клавиши — {e}")),
    }
}

// ── Конструктор команд (commands/*.toml / *.json) ─────────────

#[derive(Serialize)]
pub struct CommandEditorItemDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub requires_confirmation: bool,
    pub steps: Vec<String>,
    pub format: String,
    pub builtin: bool,
}

#[derive(Deserialize)]
pub struct CommandSaveDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub requires_confirmation: bool,
    pub steps: Vec<String>,
}

pub fn cmd_list_files(app_root: &Path) -> Vec<CommandEditorItemDto> {
    let dir = app_root.join("commands");
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let id = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        let builtin = id.starts_with("_builtin_");
        if ext == "toml" {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = toml::from_str::<TomlCmdFile>(&raw) {
                    out.push(CommandEditorItemDto {
                        id,
                        name: parsed.command.name,
                        description: parsed.command.description,
                        requires_confirmation: parsed.command.requires_confirmation,
                        steps: parsed.steps.into_iter().map(|st| st.command).collect(),
                        format: "toml".into(),
                        builtin,
                    });
                }
            }
        } else if ext == "json" {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = serde_json::from_str::<JsonCmdFile>(&raw) {
                    out.push(CommandEditorItemDto {
                        id,
                        name: parsed.name,
                        description: parsed.description,
                        requires_confirmation: parsed.requires_confirmation,
                        steps: parsed.commands,
                        format: "json".into(),
                        builtin,
                    });
                }
            }
        }
    }
    out
}

pub fn cmd_save_file(app_root: &Path, dto: CommandSaveDto) -> Result<String, String> {
    let raw_id = dto.id.trim();
    if raw_id.is_empty() || raw_id.contains('/') || raw_id.contains('\\') || raw_id.contains("..") {
        return Err("Некорректное имя файла команды".into());
    }
    let file_name = if raw_id.ends_with(".toml") {
        raw_id.to_string()
    } else {
        format!("{}.toml", raw_id.trim_end_matches(".json"))
    };
    if file_name.starts_with("_builtin_") {
        return Err("Встроенные команды _builtin_* защищены от перезаписи".into());
    }
    let steps: Vec<TomlStep> = dto
        .steps
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|command| TomlStep { command })
        .collect();
    if steps.is_empty() {
        return Err("Добавьте хотя бы одну SSH-команду".into());
    }
    let file = TomlCmdFile {
        command: TomlCmdMeta {
            name: if dto.name.trim().is_empty() {
                file_name.trim_end_matches(".toml").to_string()
            } else {
                dto.name.trim().to_string()
            },
            description: dto.description.trim().to_string(),
            requires_confirmation: dto.requires_confirmation,
        },
        steps,
    };
    let dir = app_root.join("commands");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let body = toml::to_string_pretty(&file).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(&file_name), body).map_err(|e| e.to_string())?;
    Ok(file_name)
}

pub fn cmd_delete_file(app_root: &Path, id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
        return Err("Некорректное имя файла".into());
    }
    if id.starts_with("_builtin_") {
        return Err("Встроенные команды _builtin_* нельзя удалить".into());
    }
    let path = app_root.join("commands").join(id);
    if path.is_file() {
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}


// ── Журнал работы программы (data/logs/) ─────────────────────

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
        .unwrap()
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
