use std::path::Path;

use serde::{Deserialize, Serialize};

use super::launcher::spawn_no_window;
use super::{atomic_write_file, read_settings_root_safe, ConnCfg, SettingsFile, SshSettingsDto};
pub(crate) fn load_conn_cfg(data_dir: &Path) -> (ConnCfg, Vec<String>) {
    let settings_path = data_dir.join("settings.json");
    let cfg: SettingsFile = std::fs::read_to_string(settings_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let passwords = cc_crypto::keystore::decrypt_passwords_field(data_dir, "ssh_passwords_encrypted")
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    (cfg.connection, passwords)
}


pub fn load_db_cfg(data_dir: &Path) -> (String, u16, Vec<String>) {
    let settings_path = data_dir.join("settings.json");
    let cfg: SettingsFile = std::fs::read_to_string(settings_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let mut passwords: Vec<String> = cc_crypto::keystore::decrypt_passwords_field(data_dir, "db_passwords_encrypted")
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    if passwords.is_empty() {
        passwords = cc_crypto::keystore::decrypt_passwords_field(data_dir, "ssh_passwords_encrypted")
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.to_string())
            .collect();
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
    let encrypted = cc_crypto::keystore::encrypt_passwords(data_dir, &ssh_passwords)
        .map_err(|e| format!("{e:?}"))?;

    let settings_path = data_dir.join("settings.json");
    let (mut root, _) = read_settings_root_safe(data_dir);
    if !root.is_object() {
        root = serde_json::json!({});
    }
    let conn = root
        .as_object_mut()
        .ok_or_else(|| "settings.json: некорректный JSON".to_string())?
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
    /// VNC поверх SSH-туннеля (x11vnc слушает только 127.0.0.1, трафик через direct-tcpip).
    pub vnc_ssh_tunnel: bool,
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

fn decrypt_pw_list(data_dir: &Path, field: &str) -> Vec<String> {
    cc_crypto::keystore::decrypt_passwords_field(data_dir, field)
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.to_string())
        .collect()
}

fn encrypt_pw_list(data_dir: &Path, passwords: Vec<String>) -> Result<Vec<String>, String> {
    cc_crypto::keystore::encrypt_passwords(data_dir, &passwords).map_err(|e| format!("{e:?}"))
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
        prog.file_manager_start_dir = if cfg!(feature = "public") {
            "/".to_string()
        } else {
            "/home/tc/storage/crystal-cash".to_string()
        };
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
        .unwrap_or(if cfg!(feature = "public") { "" } else { "tc" })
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

    FullSettingsDto {
        ssh_login,
        ssh_port,
        ssh_passwords: decrypt_pw_list(data_dir, "ssh_passwords_encrypted"),
        db_login,
        db_port,
        db_passwords: decrypt_pw_list(data_dir, "db_passwords_encrypted"),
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
            .ok_or_else(|| "settings.json: некорректный JSON".to_string())?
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
        .ok_or_else(|| "settings.json: некорректный JSON".to_string())?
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



