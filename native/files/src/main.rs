//! Точка входа отдельного процесса файлового менеджера cc-files.
//! Параметры передаются через переменные окружения:
//! CC_FILES_DATA_DIR, CC_FILES_HOST, CC_FILES_PORT (22),
//! CC_FILES_LOGIN (tc), CC_FILES_PASS, CC_FILES_START_DIR.

use std::path::PathBuf;

use ccfiles::{AppParams, Bootstrap, FileManager};

fn main() {
    let data_dir = std::env::var("CC_FILES_DATA_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_dir()
                .map(|d| d.join("data").join("files"))
                .unwrap_or_else(|_| PathBuf::from("data/files"))
        });

    let mut params = AppParams::new(data_dir);
    params.demo_profiles = false;
    params.theme = std::env::var("CC_FILES_THEME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "vice-dark".into());

    let host = std::env::var("CC_FILES_HOST").unwrap_or_default();
    if !host.trim().is_empty() {
        let port = std::env::var("CC_FILES_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(22);
        let user = std::env::var("CC_FILES_LOGIN")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "tc".into());
        let password = std::env::var("CC_FILES_PASS").unwrap_or_default();
        let start_dir = std::env::var("CC_FILES_START_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/home/tc/storage/crystal-cash".into());

        params.bootstrap = Some(Bootstrap {
            host,
            port,
            user,
            password,
            zone: 1,
            start_dir,
        });
    }

    match FileManager::new(params) {
        Ok(fm) => {
            if let Err(e) = fm.run() {
                eprintln!("cc-files: {e}");
            }
        }
        Err(e) => {
            eprintln!("cc-files: {e}");
        }
    }
}
