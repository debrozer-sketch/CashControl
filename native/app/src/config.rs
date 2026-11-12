//! settings.json — serde-зеркало нужных секций (только чтение).
//!
//! Паритет с питоном по данным: имена полей 1:1, неизвестные поля JSON
//! serde игнорирует сам, отсутствующие поля — дефолты из config_manager.py.

use serde::Deserialize;

#[derive(Deserialize, Default, Clone)]
pub struct Settings {
    #[serde(default)]
    pub general: GeneralSettings,
    #[serde(default)]
    pub connection: ConnectionSettings,
    #[serde(default)]
    pub programs: ProgramsSettings,
    #[serde(default)]
    pub vnc_preview: VncPreviewSettings,
    #[serde(default)]
    pub builtin: BuiltinSettings,
}

#[derive(Deserialize, Clone)]
#[serde(default)]
pub struct GeneralSettings {
    pub max_tabs: i32,
    pub info_cache_ttl: i64,
    pub info_parallel_workers: i64,
    pub theme: String,
    pub history_mode: String,
    pub setup_completed: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            max_tabs: 10,
            info_cache_ttl: 300,
            info_parallel_workers: 4,
            theme: "auto".to_string(),
            history_mode: "session".to_string(),
            setup_completed: false,
        }
    }
}

#[derive(Deserialize, Clone)]
#[serde(default)]
pub struct ConnectionSettings {
    pub ssh_login: String,
    pub ssh_passwords_encrypted: Vec<String>,
    pub ssh_port: u16,
    pub db_login: String,
    pub db_passwords_encrypted: Vec<String>,
    pub db_port: u16,
    pub vnc_port: u16,
    pub timeout: f64,
    pub ping_interval: f64,
    pub connect_timeout: f64,
    pub ssh_confirm_first_key: bool,
}

impl Default for ConnectionSettings {
    fn default() -> Self {
        Self {
            ssh_login: "tc".to_string(),
            ssh_passwords_encrypted: vec![],
            ssh_port: 22,
            db_login: "postgres".to_string(),
            db_passwords_encrypted: vec![],
            db_port: 5432,
            vnc_port: 5900,
            timeout: 10.0,
            ping_interval: 5.0,
            connect_timeout: 15.0,
            ssh_confirm_first_key: true,
        }
    }
}

#[derive(Deserialize, Clone)]
#[serde(default)]
pub struct ProgramsSettings {
    pub ssh_client_path: Option<String>,
    pub vnc_client_path: Option<String>,
    pub winscp_path: Option<String>,
    pub db_client_path: Option<String>,
    pub db_args_template: String,
}

impl Default for ProgramsSettings {
    fn default() -> Self {
        Self {
            ssh_client_path: None,
            vnc_client_path: None,
            winscp_path: None,
            db_client_path: None,
            db_args_template: "-h {host} -p {db_port} -U {db_login}".to_string(),
        }
    }
}

#[derive(Deserialize, Clone)]
#[serde(default)]
pub struct BuiltinSettings {
    pub file_manager_start_dir: String,
    pub vnc_start_mode: String,
    pub vnc_default_depth: i32,
}

impl Default for BuiltinSettings {
    fn default() -> Self {
        Self {
            file_manager_start_dir: "/home/tc/storage".to_string(),
            vnc_start_mode: "window".to_string(),
            vnc_default_depth: 32,
        }
    }
}

#[derive(Deserialize, Clone)]
#[serde(default)]
pub struct VncPreviewSettings {
    pub quality: String,
    pub color_level: String,
}

impl Default for VncPreviewSettings {
    fn default() -> Self {
        Self {
            quality: "Auto".to_string(),
            color_level: "rgb222".to_string(),
        }
    }
}

pub fn load() -> Settings {
    std::fs::read_to_string(crate::paths::config_file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"general":{"max_tabs":10,"theme":"dark"},
        "connection":{"ssh_login":"tc","ssh_port":22,"unknown_field":1},
        "future_section":{"x":1}}"#;

    #[test]
    fn parses_known_ignores_unknown() {
        let s: Settings = serde_json::from_str(SAMPLE).unwrap();
        assert_eq!(s.connection.ssh_login, "tc");
        assert_eq!(s.connection.ssh_port, 22);
        assert_eq!(s.general.max_tabs, 10);
    }

    #[test]
    fn defaults_on_garbage() {
        let s: Settings = serde_json::from_str("{oops").unwrap_or_default();
        assert_eq!(s.connection.ssh_port, 22);
        assert_eq!(s.connection.ssh_login, "tc");
    }
}
