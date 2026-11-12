//! sessions.json — список IP вкладок (атомарная запись, паритет
//! session_manager.py:save_sessions).

pub fn load() -> Vec<String> {
    load_from(&crate::paths::sessions_file())
}

pub fn save(ips: &[String]) -> Result<(), String> {
    save_to(&crate::paths::sessions_file(), ips)
}

pub fn load_from(file: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
        .unwrap_or_default()
}

pub fn save_to(file: &std::path::Path, ips: &[String]) -> Result<(), String> {
    let tmp = file.with_extension(format!("json.{}.tmp", std::process::id()));
    let body = serde_json::to_string_pretty(ips).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_corruption() {
        let dir = std::env::temp_dir().join("cc-app-test-sessions");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sessions.json");
        let ips = vec!["172.18.105.97".to_string(), "10.0.0.1".to_string()];
        save_to(&file, &ips).unwrap();
        assert_eq!(load_from(&file), ips);
        std::fs::write(&file, "{oops").unwrap();
        assert!(load_from(&file).is_empty());
    }
}
