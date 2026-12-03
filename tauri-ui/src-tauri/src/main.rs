#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let webview_dir = dir.join("data").join("webview");
                if std::fs::create_dir_all(&webview_dir).is_ok() {
                    std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", webview_dir);
                }
            }
        }
    }

    cashcontrol_tauri_lib::run()
}
