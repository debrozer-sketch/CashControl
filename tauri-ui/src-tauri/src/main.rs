#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let editor = cashcontrol_tauri_lib::editor_ops::parse_editor_args();
    let is_editor = editor.is_some();

    #[cfg(windows)]
    {
        if !cashcontrol_tauri_lib::webview_check::ensure_webview2_runtime() {
            cashcontrol_tauri_lib::webview_check::show_webview2_missing_dialog("CashControl 4");
            return;
        }
        // Окно редактора живёт рядом с главным CashControl.exe: отдельный
        // user-data-folder, иначе второй инстанс не получит профиль WebView2.
        let subdir = if is_editor { "webview_editor" } else { "webview" };
        if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    let webview_dir = dir.join("data").join(subdir);
                    if std::fs::create_dir_all(&webview_dir).is_ok() {
                        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", webview_dir);
                    }
                }
            }
        }
    }

    cashcontrol_tauri_lib::run(editor)
}
