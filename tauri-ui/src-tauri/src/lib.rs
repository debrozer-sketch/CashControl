pub mod cash_ops;
pub mod db_ops;
pub mod editor_ops;
pub mod term_ops;
pub mod updater;
pub mod vnc_ops;
pub mod webview_check;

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

use std::path::{Path, PathBuf};
use std::time::Duration;

use tauri::ipc::Response;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

fn find_ancestor(start: &Path, marker: &str) -> Option<PathBuf> {
    start.ancestors().find(|p| p.join(marker).exists()).map(Into::into)
}

fn app_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("version.txt").exists()
                || dir.join("bin").join("version.txt").exists()
                || (dir.join("bin").is_dir() && dir.join("data").is_dir())
            {
                return dir.to_path_buf();
            }
            if let Some(found) = find_ancestor(dir, "version.txt") {
                return found;
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(found) = find_ancestor(&cwd, "version.txt") {
            return found;
        }
        return cwd;
    }
    PathBuf::from(".")
}

fn data_dir() -> PathBuf {
    let d = app_root().join("data");
    let _ = std::fs::create_dir_all(&d);
    d
}

#[tauri::command]
fn load_sessions() -> Vec<String> {
    let path = data_dir().join("sessions.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

#[tauri::command]
fn save_sessions(ips: Vec<String>) -> Result<(), String> {
    let path = data_dir().join("sessions.json");
    let body = serde_json::to_string_pretty(&ips).map_err(|e| e.to_string())?;
    cash_ops::atomic_write_file(&path, body.as_bytes())
}

#[tauri::command]
fn get_ssh_settings() -> cash_ops::SshSettingsDto {
    cash_ops::get_ssh_settings(&data_dir())
}

#[tauri::command]
fn get_full_settings() -> cash_ops::FullSettingsDto {
    cash_ops::get_full_settings(&app_root(), &data_dir())
}

#[tauri::command]
fn mark_wizard_completed() -> Result<(), String> {
    cash_ops::mark_wizard_completed(&data_dir())
}

#[tauri::command]
fn save_full_settings(settings: cash_ops::FullSettingsSaveDto) -> Result<(), String> {
    cash_ops::save_full_settings(&data_dir(), settings)
}

#[tauri::command]
fn auto_find_soft() -> cash_ops::AutoFindSoftDto {
    cash_ops::auto_find_soft(&app_root())
}

#[tauri::command]
fn browse_executable_file() -> Result<Option<String>, String> {
    cash_ops::browse_executable_file(&app_root())
}

#[tauri::command]
fn open_logs_folder() -> Result<String, String> {
    let dir = data_dir().join("collected");
    let _ = std::fs::create_dir_all(&dir);
    cash_ops::open_folder_in_explorer(&dir);
    Ok(format!("Открыта папка логов: {}", dir.display()))
}

#[tauri::command]
fn open_soft_folder() -> Result<String, String> {
    let dir = app_root().join("soft");
    let _ = std::fs::create_dir_all(&dir);
    cash_ops::open_folder_in_explorer(&dir);
    Ok(format!("Открыта папка soft: {}", dir.display()))
}

#[tauri::command]
fn app_log_write(kind: String, level: String, msg: String) {
    cash_ops::append_app_log(&data_dir(), &kind, &level, &msg);
}

#[tauri::command]
fn app_logs_list(kind: String) -> Vec<String> {
    cash_ops::app_logs_list(&data_dir(), &kind)
}

#[tauri::command]
fn app_logs_read(file_name: String) -> Result<String, String> {
    cash_ops::app_logs_read(&data_dir(), &file_name)
}

#[tauri::command]
fn open_app_logs_folder() -> Result<String, String> {
    let dir = data_dir().join("logs");
    let _ = std::fs::create_dir_all(&dir);
    cash_ops::open_folder_in_explorer(&dir);
    Ok(format!("Открыта папка логов программы: {}", dir.display()))
}

#[tauri::command]
fn clear_logs_dir() -> Result<usize, String> {
    cash_ops::clear_logs_dir(&data_dir())
}

#[tauri::command]
fn save_ssh_settings(
    ssh_login: String,
    ssh_port: u16,
    ssh_passwords: Vec<String>,
) -> Result<(), String> {
    cash_ops::save_ssh_settings(&data_dir(), ssh_login, ssh_port, ssh_passwords)
}

#[tauri::command]
fn load_theme_tokens() -> Result<serde_json::Value, String> {
    let root = app_root();
    let candidates = [
        data_dir().join("themes").join("theme.json"),
        root.join("docs").join("themes").join("vice-mode.json"),
    ];
    for path in candidates {
        if path.is_file() {
            let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let val: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            return Ok(val);
        }
    }
    Err("Файл темы не найден".to_string())
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Default)]
pub struct ThemeFeaturesDto {
    pub animations: Option<bool>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct CustomThemeDto {
    pub id: String,
    pub name: String,
    pub base: String,
    pub is_light: bool,
    #[serde(default)]
    pub skin: Option<String>,
    #[serde(default)]
    pub features: Option<ThemeFeaturesDto>,
    #[serde(default)]
    pub tokens: std::collections::HashMap<String, String>,
}

fn ensure_default_themes(dir: &Path) {
    let is_empty = std::fs::read_dir(dir)
        .map(|mut it| it.next().is_none())
        .unwrap_or(true);
    if !is_empty {
        return;
    }

    let defaults: [(&str, &str); 5] = [
        (
            "light.json",
            r##"{
  "id": "light",
  "name": "Светлая",
  "base": "light",
  "is_light": true,
  "tokens": {
    "--bg-primary": "#ffffff",
    "--app-bg": "#f6f7fb",
    "--bg-rail": "#f3f4f8",
    "--bg-topbar": "#f3f4f8",
    "--bg-topbar-solid": "#ffffff",
    "--bg-secondary": "#f3f4f8",
    "--bg-surface": "#ffffff",
    "--bg-nested": "#eef0f6",
    "--bg-hover": "#e5e8ef",
    "--text-primary": "#1a1a2e",
    "--text-secondary": "#555a6e",
    "--border-primary": "#d5d9e2",
    "--accent": "#0078d4",
    "--accent-secondary": "#00998f",
    "--accent-coral": "#d96b27",
    "--accent-glow": "rgba(0, 120, 212, 0.20)",
    "--info": "#2196f3",
    "--warning": "#9a520b",
    "--success": "#2e7d32",
    "--error": "#c62828",
    "--vnc-bg": "#141729",
    "--depth-bg": "#3d4358"
  }
}"##,
        ),
        (
            "dark.json",
            r##"{
  "id": "dark",
  "name": "Тёмная",
  "base": "dark",
  "is_light": false,
  "tokens": {
    "--bg-primary": "#1e1e22",
    "--app-bg": "#1b1b1f",
    "--bg-rail": "#232328",
    "--bg-topbar": "#25252b",
    "--bg-topbar-solid": "#161B22",
    "--bg-secondary": "#25252b",
    "--bg-surface": "#2a2a31",
    "--bg-nested": "#32323b",
    "--bg-hover": "#3a3a45",
    "--text-primary": "#e6e6eb",
    "--text-secondary": "#a2a4b0",
    "--border-primary": "#3d3e48",
    "--accent": "#2b88d8",
    "--accent-secondary": "#4db6ac",
    "--accent-coral": "#ffa726",
    "--accent-glow": "rgba(43, 136, 216, 0.30)",
    "--warning": "#ffa726",
    "--success": "#66bb6a",
    "--error": "#ef5350",
    "--vnc-bg": "#12131c",
    "--depth-bg": "#2e303b"
  }
}"##,
        ),
        (
            "vice-light.json",
            r##"{
  "id": "vice-light",
  "name": "Vice City Sunset",
  "base": "vice-light",
  "is_light": true,
  "tokens": {
    "--bg-primary": "#FFF5EF",
    "--app-bg": "radial-gradient(circle at 86% 14%, rgba(255, 198, 128, 0.62) 0%, rgba(232, 78, 135, 0.22) 38%, transparent 68%), radial-gradient(circle at 12% 88%, rgba(38, 157, 155, 0.18) 0%, transparent 56%), linear-gradient(135deg, #DDE3F6 0%, #F5D5DC 46%, #FDE2C8 100%)",
    "--shadow-card": "0 3px 12px rgba(88, 52, 74, 0.07)",
    "--sunset-gradient": "linear-gradient(90deg, #E84E87 0%, #F28B50 22%, #F6C26B 42%, #269D9B 64%, #7B61FF 84%, #E84E87 100%)",
    "--neon-display": "block",
    "--bg-rail": "rgba(255, 249, 246, 0.92)",
    "--bg-topbar": "rgba(252, 236, 232, 0.88)",
    "--bg-topbar-solid": "#FCECE8",
    "--bg-secondary": "#F8EAE8",
    "--bg-surface": "rgba(255, 251, 248, 0.84)",
    "--bg-nested": "#F8EAE8",
    "--bg-hover": "#F9D7D5",
    "--text-primary": "#382D43",
    "--text-secondary": "#77677D",
    "--border-primary": "#EBD5D2",
    "--accent": "#E84E87",
    "--accent-secondary": "#269D9B",
    "--accent-coral": "#E77B62",
    "--accent-glow": "rgba(232, 78, 135, 0.22)",
    "--info": "#269D9B",
    "--warning": "#C85A32",
    "--success": "#1E8E68",
    "--error": "#D13B52",
    "--vnc-bg": "#1A1426",
    "--depth-bg": "#3D2F4C"
  }
}"##,
        ),
        (
            "vice-dark.json",
            r##"{
  "id": "vice-dark",
  "name": "Vice City Midnight",
  "base": "vice-dark",
  "is_light": false,
  "tokens": {
    "--bg-primary": "#100D19",
    "--app-bg": "radial-gradient(ellipse 62% 52% at 90% 10%, rgba(255, 77, 157, 0.09) 0%, transparent 64%), radial-gradient(ellipse 58% 48% at 10% 92%, rgba(69, 229, 220, 0.07) 0%, transparent 62%), #100D19",
    "--shadow-card": "0 4px 16px rgba(6, 4, 14, 0.42)",
    "--sunset-gradient": "linear-gradient(90deg, #FF4D9D 0%, #FF9678 24%, #FFD166 44%, #45E5DC 66%, #9B6BFF 84%, #FF4D9D 100%)",
    "--neon-display": "block",
    "--bg-rail": "#171323",
    "--bg-topbar": "#191426",
    "--bg-topbar-solid": "#191426",
    "--bg-secondary": "#191426",
    "--bg-surface": "#201A31",
    "--bg-nested": "#29213D",
    "--bg-hover": "#2E2447",
    "--text-primary": "#F5F0FA",
    "--text-secondary": "#AAA0BD",
    "--border-primary": "#39304F",
    "--accent": "#FF4D9D",
    "--accent-secondary": "#45E5DC",
    "--accent-coral": "#FF9678",
    "--accent-glow": "rgba(255, 77, 157, 0.28)",
    "--info": "#45E5DC",
    "--warning": "#FF9678",
    "--success": "#38E0A5",
    "--error": "#FF5C7C",
    "--vnc-bg": "#0C0914",
    "--depth-bg": "#29213D"
  }
}"##,
        ),
        (
            "win95.json",
            r##"{
  "id": "win95",
  "name": "Windows 95",
  "base": "win95",
  "is_light": true,
  "skin": "win95",
  "features": { "animations": false },
  "tokens": {}
}"##,
        ),
    ];

    for (fname, body) in defaults {
        let _ = std::fs::write(dir.join(fname), body);
    }
}

#[tauri::command]
fn win_minimize(window: tauri::Window) {
    let _ = window.minimize();
}

#[tauri::command]
fn win_toggle_maximize(window: tauri::Window) {
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
    } else {
        let _ = window.maximize();
    }
}

#[tauri::command]
fn win_close(window: tauri::Window) {
    let _ = window.close();
}

#[tauri::command]
fn win_start_drag(window: tauri::Window) {
    let _ = window.start_dragging();
}

pub fn load_custom_themes_from(data_dir: &Path) -> Vec<CustomThemeDto> {
    let dir = data_dir.join("themes");
    let _ = std::fs::create_dir_all(&dir);
    ensure_default_themes(&dir);
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(t) = serde_json::from_str::<CustomThemeDto>(&raw) {
                if !t.id.trim().is_empty() && !t.name.trim().is_empty() {
                    out.push(t);
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[tauri::command]
fn list_custom_themes() -> Vec<CustomThemeDto> {
    load_custom_themes_from(&data_dir())
}

#[tauri::command]
fn open_themes_folder() -> Result<String, String> {
    let dir = data_dir().join("themes");
    let _ = std::fs::create_dir_all(&dir);
    cash_ops::open_folder_in_explorer(&dir);
    Ok("Открыта папка themes".into())
}

#[tauri::command]
async fn check_tcp_port(host: String, port: u16, timeout_ms: u64) -> bool {
    let addr = format!("{host}:{port}");
    let dur = Duration::from_millis(timeout_ms.clamp(100, 10_000));
    matches!(
        tokio::time::timeout(dur, tokio::net::TcpStream::connect(&addr)).await,
        Ok(Ok(_))
    )
}

#[tauri::command]
async fn collect_cash_info(ip: String) -> cash_ops::CashInfoResponse {
    cash_ops::collect_cash_info(&ip, &app_root(), &data_dir()).await
}

#[tauri::command]
async fn exec_cash_action(ip: String, action: String) -> Result<String, String> {
    cash_ops::exec_cash_action(&ip, &action, &data_dir(), &app_root()).await
}

#[tauri::command]
fn list_user_commands() -> Vec<cash_ops::UserCommandDto> {
    cash_ops::list_user_commands(&app_root())
}

#[tauri::command]
async fn run_user_command(
    ip: String,
    cmd_file: String,
    user_input: Option<String>,
    cash_type: Option<String>,
) -> Result<String, String> {
    cash_ops::run_user_command(&ip, &cmd_file, user_input, cash_type, &app_root(), &data_dir()).await
}

#[tauri::command]
fn aliases_list() -> std::collections::HashMap<String, String> {
    cash_ops::aliases_list(&data_dir())
}

#[tauri::command]
fn alias_set(key: String, name: String) -> Result<(), String> {
    cash_ops::alias_set(&data_dir(), &key, &name)
}

#[tauri::command]
fn alias_delete(key: String) -> Result<(), String> {
    cash_ops::alias_delete(&data_dir(), &key)
}



#[tauri::command]
fn launch_terminal(ip: String, theme: Option<String>) -> Result<String, String> {
    cash_ops::launch_terminal(&ip, theme.as_deref(), &app_root(), &data_dir())
}

#[tauri::command]
async fn launch_file_manager(ip: String, theme: Option<String>) -> Result<String, String> {
    cash_ops::launch_file_manager(&ip, theme.as_deref(), &app_root(), &data_dir()).await
}

#[cfg(not(feature = "public"))]
#[tauri::command]
async fn collect_cash_logs(app: AppHandle, ip: String) -> Result<String, String> {
    cash_ops::collect_cash_logs(&app, &ip, &data_dir()).await
}

#[cfg(not(feature = "public"))]
#[tauri::command]
fn kb_get_layouts(model_hint: Option<String>) -> cash_ops::KbLayoutDto {
    cash_ops::kb_get_layouts(&data_dir(), model_hint.as_deref())
}

#[cfg(not(feature = "public"))]
#[tauri::command]
fn kb_load_layout(stem: String) -> cash_ops::KbLayoutDto {
    cash_ops::kb_load_layout(&data_dir(), &stem)
}

#[cfg(not(feature = "public"))]
#[tauri::command]
fn kb_save_layout(stem: String, buttons: Vec<cash_ops::KeyBtnDto>) -> Result<(), String> {
    cash_ops::kb_save_layout(&data_dir(), &stem, buttons)
}

#[cfg(not(feature = "public"))]
#[tauri::command]
async fn kb_send_key(ip: String, action: String) -> Result<String, String> {
    cash_ops::kb_send_key(&ip, &action, &data_dir()).await
}

#[tauri::command]
fn cmd_list_files() -> Vec<cash_ops::CommandEditorItemDto> {
    cash_ops::cmd_list_files(&app_root())
}

#[tauri::command]
fn cmd_save_file(cmd: cash_ops::CommandSaveDto) -> Result<String, String> {
    cash_ops::cmd_save_file(&app_root(), cmd)
}

#[tauri::command]
fn cmd_delete_file(id: String) -> Result<(), String> {
    cash_ops::cmd_delete_file(&app_root(), &id)
}

#[tauri::command]
fn open_commands_folder() -> Result<String, String> {
    let dir = app_root().join("commands");
    let _ = std::fs::create_dir_all(&dir);
    cash_ops::open_folder_in_explorer(&dir);
    Ok(format!("Открыта папка команд: {}", dir.display()))
}

#[tauri::command]
fn open_data_folder() -> Result<String, String> {
    let dir = data_dir();
    cash_ops::open_folder_in_explorer(&dir);
    Ok("Открыта папка data".into())
}

#[tauri::command]
async fn open_terminal_window(app: AppHandle, ip: String) -> Result<(), String> {
    let label = format!("term_{}", ip.replace('.', "_"));
    if let Some(win) = app.get_webview_window(&label) {
        let _ = win.set_focus();
        return Ok(());
    }
    let init_json = serde_json::json!({ "view": "terminal", "ip": ip }).to_string();
    let init_script = format!("window.__CC_INIT__ = {init_json};");
    let ip_for_close = ip.clone();
    let win = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title(format!("SSH Терминал — {ip}"))
        .inner_size(860.0, 560.0)
        .min_inner_size(520.0, 340.0)
        .initialization_script(&init_script)
        .build()
        .map_err(|e| format!("Окно терминала: {e}"))?;
    win.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            let ip_c = ip_for_close.clone();
            tauri::async_runtime::spawn(async move {
                term_ops::close(&ip_c).await;
            });
        }
    });
    Ok(())
}

#[tauri::command]
async fn term_open(ip: String, cols: u32, rows: u32) -> Result<(), String> {
    term_ops::open(ip, cols, rows, &data_dir()).await
}

#[tauri::command]
fn term_poll(ip: String) -> term_ops::TermPollDto {
    term_ops::poll(&ip)
}

#[tauri::command]
fn term_write(ip: String, data: String) {
    term_ops::write(&ip, &data);
}

#[tauri::command]
fn term_resize(ip: String, cols: u32, rows: u32) {
    term_ops::resize(&ip, cols, rows);
}

#[tauri::command]
async fn term_close(ip: String) {
    term_ops::close(&ip).await;
}

#[tauri::command]
async fn vnc_connect(ip: String, depth: u8) -> Result<(), String> {
    vnc_ops::connect(ip, 5900, depth, &data_dir()).await
}

#[tauri::command]
fn vnc_poll_state(ip: String) -> vnc_ops::VncStateDto {
    vnc_ops::poll_state(&ip)
}

#[tauri::command]
fn vnc_poll_frame(ip: String) -> Response {
    vnc_ops::poll_frame(&ip)
}

#[tauri::command]
fn vnc_request_full_frame(ip: String) {
    vnc_ops::request_full_frame(&ip);
}

#[tauri::command]
async fn vnc_disconnect(ip: String) {
    vnc_ops::disconnect(&ip).await;
}

#[tauri::command]
async fn vnc_pointer(ip: String, x: u16, y: u16, mask: u8) {
    vnc_ops::send_pointer(&ip, x, y, mask).await;
}

#[tauri::command]
async fn vnc_key(ip: String, keysym: u32, down: bool) {
    vnc_ops::send_key(&ip, keysym, down).await;
}

#[tauri::command]
async fn vnc_set_depth(ip: String, depth: u8) {
    vnc_ops::set_depth(&ip, depth).await;
}


#[cfg(not(feature = "public"))]
#[tauri::command]
async fn open_keyboard_window(
    app: AppHandle,
    ip: String,
    theme: Option<String>,
    model_hint: Option<String>,
) -> Result<(), String> {
    let label = format!("kb_{}", ip.replace('.', "_"));
    if let Some(win) = app.get_webview_window(&label) {
        let t = theme.unwrap_or_else(|| "light".into());
        let _ = win.eval(&format!(
            "if (typeof window.__CC_APPLY_THEME__ === 'function') {{ window.__CC_APPLY_THEME__({}); }}",
            serde_json::to_string(&t).unwrap_or_else(|_| "\"light\"".into())
        ));
        let _ = win.set_focus();
        return Ok(());
    }
    let init_json = serde_json::json!({
        "view": "keyboard",
        "ip": ip,
        "theme": theme.unwrap_or_else(|| "light".into()),
        "modelHint": model_hint
    })
    .to_string();
    let init_script = format!("window.__CC_INIT__ = {init_json};");
    WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title(format!("Клавиатура POS — {ip}"))
        .inner_size(980.0, 540.0)
        .min_inner_size(680.0, 400.0)
        .initialization_script(&init_script)
        .build()
        .map_err(|e| format!("Окно клавиатуры: {e}"))?;
    Ok(())
}

#[tauri::command]
async fn launch_vnc(app: AppHandle, ip: String, theme: Option<String>) -> Result<String, String> {
    let prog = cash_ops::load_programs_cfg(&data_dir());
    let ext = prog.vnc_client_path.trim().to_string();
    let is_fs = prog.vnc_start_mode == "fullscreen";

    if !ext.is_empty() && Path::new(&ext).is_file() {
        vnc_ops::ensure_x11vnc(&ip, 5900, &data_dir(), false).await?;
        let mut cmd = std::process::Command::new(&ext);
        let low = ext.to_ascii_lowercase();
        if low.contains("tvnviewer") || low.contains("tightvnc") {
            cmd.args([format!("-host={ip}"), "-port=5900".to_string()]);
            if is_fs {
                cmd.arg("-fullscreen");
            }
        } else {
            cmd.arg(format!("{ip}:5900"));
            if is_fs {
                cmd.arg("-FullScreen");
            }
        }
        spawn_no_window(&mut cmd)
            .map_err(|e| format!("Не удалось запустить внешний VNC: {e}"))?;
        return Ok(format!("{ip}: открыт внешний VNC-клиент"));
    }

    let label = format!("vnc_{}", ip.replace('.', "_"));
    if let Some(win) = app.get_webview_window(&label) {
        let t = theme.unwrap_or_else(|| "light".into());
        let _ = win.eval(&format!(
            "if (typeof window.__CC_APPLY_THEME__ === 'function') {{ window.__CC_APPLY_THEME__({}); }}",
            serde_json::to_string(&t).unwrap_or_else(|_| "\"light\"".into())
        ));
        let _ = win.set_focus();
        return Ok(format!("{ip}: окно VNC активно"));
    }
    let init_json = serde_json::json!({
        "view": "vnc",
        "ip": ip,
        "theme": theme.unwrap_or_else(|| "light".into()),
        "depth": prog.vnc_default_depth
    })
    .to_string();
    let init_script = format!("window.__CC_INIT__ = {init_json};");
    let ip_for_close = ip.clone();
    let win = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title(format!("VNC — {ip}"))
        .inner_size(1024.0, 740.0)
        .min_inner_size(640.0, 480.0)
        .fullscreen(is_fs)
        .initialization_script(&init_script)
        .build()
        .map_err(|e| format!("Окно VNC: {e}"))?;
    win.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            let ip_c = ip_for_close.clone();
            tauri::async_runtime::spawn(async move {
                vnc_ops::disconnect(&ip_c).await;
            });
        }
    });
    Ok(format!("{ip}: открыто окно VNC"))
}

#[tauri::command]
async fn open_db_window(app: AppHandle, ip: String, theme: Option<String>) -> Result<(), String> {
    let prog = cash_ops::load_programs_cfg(&data_dir());
    let ext = prog.db_client_path.trim().to_string();
    if !ext.is_empty() && Path::new(&ext).is_file() {
        let (db_login, db_port, _) = cash_ops::load_db_cfg(&data_dir());
        let args_str = prog
            .db_args_template
            .replace("{host}", &ip)
            .replace("{db_port}", &db_port.to_string())
            .replace("{db_login}", &db_login);
        let mut cmd = std::process::Command::new(&ext);
        for arg in args_str.split_whitespace() {
            cmd.arg(arg);
        }
        spawn_no_window(&mut cmd)
            .map_err(|e| format!("Не удалось запустить внешний БД-клиент: {e}"))?;
        return Ok(());
    }

    let exe_name = if cfg!(windows) { "cc-dbui.exe" } else { "cc-dbui" };
    let mut candidates = Vec::new();
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            candidates.push(dir.join(exe_name));
            candidates.push(dir.join("bin").join(exe_name));
        }
    }
    candidates.push(app_root().join("bin").join(exe_name));
    candidates.push(app_root().join(exe_name));
    candidates.push(app_root().join("tauri-ui").join("src-tauri").join("target").join("release").join(exe_name));
    candidates.push(app_root().join("tauri-ui").join("src-tauri").join("target").join("debug").join(exe_name));

    if let Some(bin) = candidates.into_iter().find(|p| p.is_file()) {
        let mut cmd = std::process::Command::new(&bin);
        cmd.current_dir(app_root())
            .env("DBUI_IP", &ip)
            .env("DBUI_THEME", theme.unwrap_or_else(|| "light".into()))
            .env("DBUI_DATA_DIR", data_dir());
        spawn_no_window(&mut cmd)
            .map_err(|e| format!("Не удалось запустить cc-dbui: {e}"))?;
        return Ok(());
    }

    let label = format!("db_{}", ip.replace('.', "_"));
    if let Some(win) = app.get_webview_window(&label) {
        let t = theme.unwrap_or_else(|| "light".into());
        let _ = win.eval(&format!(
            "if (typeof window.__CC_APPLY_THEME__ === 'function') {{ window.__CC_APPLY_THEME__({}); }}",
            serde_json::to_string(&t).unwrap_or_else(|_| "\"light\"".into())
        ));
        let _ = win.set_focus();
        return Ok(());
    }
    let init_json = serde_json::json!({
        "view": "db",
        "ip": ip,
        "theme": theme.unwrap_or_else(|| "light".into())
    }).to_string();
    let init_script = format!("window.__CC_INIT__ = {init_json};");
    WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title(format!("PostgreSQL — {ip}"))
        .inner_size(1120.0, 720.0)
        .min_inner_size(760.0, 500.0)
        .initialization_script(&init_script)
        .build()
        .map_err(|e| format!("Окно БД: {e}"))?;
    Ok(())
}

#[tauri::command]
async fn db_list_databases(ip: String) -> Result<Vec<String>, String> {
    db_ops::list_databases(None, &ip, &data_dir()).await
}

#[tauri::command]
async fn db_list_tables(ip: String, database: String) -> Result<Vec<db_ops::DbTableDto>, String> {
    db_ops::list_tables(None, &ip, &database, &data_dir()).await
}

#[tauri::command]
async fn db_query(ip: String, database: String, sql: String) -> Result<db_ops::DbQueryResponse, String> {
    db_ops::run_query(None, &ip, &database, &sql, &data_dir()).await
}


#[tauri::command]
async fn db_update_cell(
    ip: String,
    database: String,
    schema: String,
    table: String,
    column: String,
    new_value: Option<String>,
    pk_column: String,
    pk_value: String,
) -> Result<u64, String> {
    db_ops::update_cell(
        None,
        &ip,
        &database,
        &schema,
        &table,
        &column,
        new_value,
        &pk_column,
        pk_value,
        &data_dir(),
    )
    .await
}


#[tauri::command]
async fn db_table_meta(
    ip: String,
    database: String,
    schema: String,
    table: String,
) -> Result<db_ops::DbTableMetaDto, String> {
    db_ops::table_meta(None, &ip, &database, &schema, &table, &data_dir()).await
}

#[tauri::command]
async fn db_foreign_keys(
    ip: String,
    database: String,
    schema: String,
    table: String,
) -> Result<Vec<db_ops::DbForeignKeyDto>, String> {
    db_ops::foreign_keys(None, &ip, &database, &schema, &table, &data_dir()).await
}

#[tauri::command]
async fn db_insert_row(
    ip: String,
    database: String,
    schema: String,
    table: String,
    columns: Vec<String>,
    values: Vec<Option<String>>,
) -> Result<u64, String> {
    db_ops::insert_row(
        None,
        &ip,
        &database,
        &schema,
        &table,
        columns,
        values,
        &data_dir(),
    )
    .await
}

#[tauri::command]
async fn db_delete_rows(
    ip: String,
    database: String,
    schema: String,
    table: String,
    pk_column: String,
    pk_values: Vec<String>,
) -> Result<u64, String> {
    db_ops::delete_rows(
        None,
        &ip,
        &database,
        &schema,
        &table,
        &pk_column,
        pk_values,
        &data_dir(),
    )
    .await
}

#[tauri::command]
fn db_set_connection(ip: String, port: u16, login: String, password: String) -> Result<(), String> {
    let clean_ip = ip.trim().to_string();
    if clean_ip.is_empty() {
        return Err("Укажите IP / хост".into());
    }
    db_ops::set_custom_connection("", &clean_ip, port, login.trim(), &password);
    let path = data_dir().join("db_hosts.json");
    let mut list: Vec<serde_json::Value> = std::fs::read_to_string(&path)
        .ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    list.retain(|x| x.get("ip").and_then(|v| v.as_str()) != Some(clean_ip.as_str()));
    list.insert(0, serde_json::json!({ "ip": clean_ip, "port": port, "login": login.trim() }));
    list.truncate(20);
    if let Ok(txt) = serde_json::to_string_pretty(&list) {
        let _ = std::fs::write(&path, txt);
    }
    Ok(())
}

#[tauri::command]
fn is_public_build() -> bool {
    cfg!(feature = "public")
}

fn open_update_notice(app: &AppHandle, outcome: &updater::AutoUpdateOutcome) {
    let _ = app.emit("cc-update-notice", serde_json::json!({
        "version": outcome.version,
        "changelog": outcome.changelog,
        "count": outcome.applied.len(),
    }));
}

#[derive(serde::Serialize)]
struct UpdateRootProbe {
    ok: bool,
    resolved: String,
    message: String,
}

#[tauri::command]
fn probe_update_root(root: String) -> UpdateRootProbe {
    let r = root.trim();
    if r.is_empty() {
        return UpdateRootProbe { ok: false, resolved: String::new(), message: "Укажите адрес обновлений".into() };
    }
    let is_http = r.starts_with("http://") || r.starts_with("https://");
    let candidates: Vec<(String, String)> = if is_http {
        let base = r.trim_end_matches('/');
        vec![
            (format!("{base}/upd/manifest.json"), base.to_string()),
            (format!("{base}/manifest.json"), base.to_string()),
        ]
    } else {
        let base = r.trim_end_matches(['\\', '/']);
        vec![
            (format!("{base}\\upd\\manifest.json"), base.to_string()),
            (format!("{base}\\manifest.json"), base.to_string()),
        ]
    };
    for (url, resolved) in candidates {
        let raw = if is_http {
            updater::fetch_bytes(&url).ok()
        } else {
            std::fs::read(&url).ok()
        };
        if let Some(raw) = raw {
            if let Ok(m) = serde_json::from_slice::<updater::UpdateManifest>(&raw) {
                return UpdateRootProbe {
                    ok: true,
                    resolved,
                    message: format!("Путь корректный: найден manifest.json, модулей: {}", m.modules.len()),
                };
            }
        }
    }
    UpdateRootProbe {
        ok: false,
        resolved: r.to_string(),
        message: "Не найден корректный upd\\manifest.json — проверьте адрес".into(),
    }
}

#[tauri::command]
fn check_and_apply_updates(app: AppHandle, source_url: String) -> Result<updater::AutoUpdateOutcome, String> {
    let outcome = updater::apply_hot_updates(&source_url, &app_root(), &data_dir())?;
    if outcome.show_notice {
        open_update_notice(&app, &outcome);
    }
    Ok(outcome)
}

#[tauri::command]
fn catalog_list(catalog_url: String) -> Result<Vec<updater::CatalogItemView>, String> {
    updater::list_catalog(&catalog_url, &app_root())
}

#[tauri::command]
fn catalog_preview(catalog_base: String, url: String) -> Result<String, String> {
    updater::preview_catalog_item(&catalog_base, &url)
}

#[tauri::command]
fn catalog_install(item: updater::CatalogItem, catalog_base: String) -> Result<String, String> {
    updater::install_catalog_item(&item, &catalog_base, &app_root())
}

#[tauri::command]
fn catalog_remove(install_path: String) -> Result<String, String> {
    updater::remove_catalog_item(&install_path, &app_root())
}

#[tauri::command]
fn get_app_info() -> serde_json::Value {
    serde_json::json!({
        "name": "CashControl",
        "version": env!("CARGO_PKG_VERSION"),
        "engine": "Tauri v2 + Rust",
        "shots_dir": app_root().join("docs").join("screenshots").display().to_string()
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run(editor_launch: Option<editor_ops::EditorLaunch>) {
    if let Some(ed) = editor_launch {
        run_editor_mode(ed);
        return;
    }
    cash_ops::append_app_log(&data_dir(), "app", "INFO", &format!("Запуск CashControl {}", env!("CARGO_PKG_VERSION")));
    updater::apply_pending_modules(&app_root(), &data_dir());
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            load_sessions,
            save_sessions,
            get_ssh_settings,
            get_full_settings,
            save_full_settings,
            mark_wizard_completed,
            auto_find_soft,
            browse_executable_file,
            open_logs_folder,
            open_soft_folder,
            app_log_write,
            app_logs_list,
            app_logs_read,
            open_app_logs_folder,
            clear_logs_dir,
            save_ssh_settings,
            load_theme_tokens,
            list_custom_themes,
            open_themes_folder,
            check_tcp_port,
            collect_cash_info,
            exec_cash_action,
            list_user_commands,
            run_user_command,
            aliases_list,
            alias_set,
            alias_delete,
            launch_terminal,
            launch_file_manager,
            #[cfg(not(feature = "public"))]
            collect_cash_logs,
            #[cfg(not(feature = "public"))]
            kb_get_layouts,
            #[cfg(not(feature = "public"))]
            kb_load_layout,
            #[cfg(not(feature = "public"))]
            kb_save_layout,
            #[cfg(not(feature = "public"))]
            kb_send_key,
            cmd_list_files,
            cmd_save_file,
            cmd_delete_file,
            open_commands_folder,
            open_data_folder,
            win_minimize,
            win_toggle_maximize,
            win_close,
            win_start_drag,
            open_terminal_window,
            term_open,
            term_poll,
            term_write,
            term_resize,
            term_close,
            launch_vnc,
            vnc_connect,
            vnc_poll_state,
            vnc_poll_frame,
            vnc_request_full_frame,
            vnc_disconnect,
            vnc_pointer,
            vnc_key,
            vnc_set_depth,
            #[cfg(not(feature = "public"))]
            open_keyboard_window,
            open_db_window,
            db_list_databases,
            db_list_tables,
            db_query,
            db_update_cell,
            db_insert_row,
            db_table_meta,
            db_foreign_keys,
            db_delete_rows,
            db_set_connection,
            is_public_build,
            get_app_info,
            check_and_apply_updates,
            probe_update_root,
            catalog_list,
            catalog_preview,
            catalog_install,
            catalog_remove
        ])
        .setup(|app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title(format!("CashControl {}", env!("CARGO_PKG_VERSION")))
                .inner_size(1240.0, 780.0)
                .min_inner_size(900.0, 600.0)
                .resizable(true)
                .decorations(false)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running CashControl Tauri application");
}

// ── Режим редактора (--editor) ───────────────────────────────────────

fn run_editor_mode(ed: editor_ops::EditorLaunch) {
    let theme = ed.theme.clone();
    let file_path = ed.file.display().to_string();
    let title = ed.title.clone();
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            editor_read_file,
            editor_write_file,
            editor_force_close,
            win_minimize,
            win_toggle_maximize,
            win_close,
            win_start_drag
        ])
        .setup(move |app| {
            let init_json = serde_json::json!({
                "view": "editor",
                "filePath": file_path,
                "title": title,
                "theme": theme
            })
            .to_string();
            let init_script = format!("window.__CC_INIT__ = {init_json};");
            let handle = app.handle().clone();
            let win = WebviewWindowBuilder::new(app, "editor", WebviewUrl::App("index.html".into()))
                .title(format!("{} — Редактор", ed.title))
                .inner_size(1100.0, 800.0)
                .min_inner_size(640.0, 420.0)
                .decorations(false)
                .initialization_script(&init_script)
                .build()?;
            win.on_window_event(move |event| {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    // Любое закрытие (Alt+F4, кнопка тайтлбара) сначала
                    // гасим: фронтенд проверяет несохранённые правки и
                    // завершает окно через editor_force_close (destroy
                    // минует CloseRequested — без повторного цикла).
                    api.prevent_close();
                    let _ = handle.emit("cc-editor-close-request", ());
                }
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running CashControl editor window");
}

#[tauri::command]
fn editor_read_file(path: String, encoding_override: Option<String>) -> Result<editor_ops::EditorReadDto, String> {
    editor_ops::read_file(&path, encoding_override)
}

#[tauri::command]
fn editor_force_close(window: tauri::Window) {
    let _ = window.destroy();
}

#[tauri::command]
fn editor_write_file(
    path: String,
    text: String,
    encoding: String,
    bom: bool,
    line_ending: String,
) -> Result<(), String> {
    editor_ops::write_file(&path, &text, &encoding, bom, &line_ending)
}

#[cfg(test)]
mod theme_tests {
    use super::*;

    fn temp_themes_dir(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "cc4_theme_test_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("themes")).unwrap();
        root
    }

    #[test]
    fn regress_old_theme_json_without_new_fields_parses() {
        let raw = r##"{
          "id": "legacy",
          "name": "Legacy",
          "base": "dark",
          "is_light": false,
          "tokens": { "--accent": "#ff0000" }
        }"##;
        let t: CustomThemeDto = serde_json::from_str(raw).unwrap();
        assert_eq!(t.id, "legacy");
        assert!(t.skin.is_none());
        assert!(t.features.is_none());
        assert_eq!(t.tokens.get("--accent").map(String::as_str), Some("#ff0000"));
    }

    #[test]
    fn regress_v2_theme_json_parses() {
        let raw = r##"{
          "id": "win95-custom",
          "name": "Win95 Custom",
          "base": "win95",
          "is_light": true,
          "skin": "win95",
          "features": { "animations": false },
          "tokens": { "--accent": "#000080" }
        }"##;
        let t: CustomThemeDto = serde_json::from_str(raw).unwrap();
        assert_eq!(t.skin.as_deref(), Some("win95"));
        assert_eq!(t.features.and_then(|f| f.animations), Some(false));
    }

    #[test]
    fn regress_empty_dir_gets_win95_and_existing_dir_is_untouched() {
        let root = temp_themes_dir("defaults");
        let themes = load_custom_themes_from(&root);
        assert!(themes.iter().any(|t| t.id == "win95"));
        assert!(root.join("themes").join("win95.json").is_file());

        let existing = temp_themes_dir("existing");
        let custom = existing.join("themes").join("legacy.json");
        std::fs::write(
            &custom,
            r#"{"id":"legacy","name":"Legacy","base":"dark","is_light":false,"tokens":{}}"#,
        )
        .unwrap();
        let before = std::fs::read_to_string(&custom).unwrap();
        let themes2 = load_custom_themes_from(&existing);
        assert!(themes2.iter().any(|t| t.id == "legacy"));
        assert_eq!(std::fs::read_to_string(&custom).unwrap(), before);
        assert!(!existing.join("themes").join("light.json").exists());
        assert!(!existing.join("themes").join("win95.json").exists());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&existing);
    }
}
