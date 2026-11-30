//! Рабочие пути приложения: паритет path_resolver.py (dev/dist).

use std::path::{Path, PathBuf};

fn find_ancestor(start: &Path, marker: &str) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|p| p.join(marker).exists())
        .map(Into::into)
}

pub fn app_root() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .expect("exe path")
        .parent()
        .expect("exe dir")
        .to_path_buf();
    // dist-раскладка v4: бинарники в <root>\bin\, version.txt рядом с ними.
    if exe_dir.file_name().map(|n| n == "bin").unwrap_or(false)
        && exe_dir.join("version.txt").exists()
    {
        if let Some(root) = exe_dir.parent() {
            return root.to_path_buf();
        }
    }
    // exe лежит прямо в корне рядом с version.txt (или старая dist-раскладка).
    if exe_dir.join("version.txt").exists() {
        return exe_dir;
    }
    // dev: exe в native/target/{debug,release}/... — ищем pyproject.toml вверх.
    find_ancestor(&exe_dir, "version.txt")
        .or_else(|| find_ancestor(&std::env::current_dir().expect("cwd"), "version.txt"))
        .expect("app root: ни dist-раскладка, ни pyproject.toml не найдены")
}

/// Каталог внешних клиентов (soft/vncviewer*.exe) — паритет get_soft_dir.
pub fn soft_dir() -> PathBuf {
    let d = app_root().join("soft");
    std::fs::create_dir_all(&d).expect("create soft dir");
    d
}

pub fn data_dir() -> PathBuf {
    let d = app_root().join("data");
    std::fs::create_dir_all(&d).expect("create data dir");
    d
}

pub fn config_file() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn sessions_file() -> PathBuf {
    data_dir().join("sessions.json")
}

pub fn keystore_file() -> PathBuf {
    data_dir().join(".keystore")
}

/// Единое хранилище ключей хостов — паритет с python
/// (default_known_hosts_path: data/known_hosts).
pub fn known_hosts_file() -> PathBuf {
    data_dir().join("known_hosts")
}

pub fn usb_mapping_file() -> PathBuf {
    data_dir().join("usb_id_mapping.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_root_found() {
        let root = app_root();
        assert!(
            root.join("version.txt").exists() || root.join("version.txt").exists(),
            "root={root:?}"
        );
    }

    #[test]
    fn file_names() {
        assert_eq!(config_file().file_name().unwrap(), "settings.json");
        assert_eq!(sessions_file().file_name().unwrap(), "sessions.json");
        assert_eq!(keystore_file().file_name().unwrap(), ".keystore");
        assert_eq!(
            usb_mapping_file().file_name().unwrap(),
            "usb_id_mapping.json"
        );
    }
}
