mod cash_ops;
mod db_ops;
mod term_ops;
mod vnc_ops;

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
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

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

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct CustomThemeDto {
    id: String,
    name: String,
    base: String,
    is_light: bool,
    tokens: std::collections::HashMap<String, String>,
}

#[tauri::command]
fn list_custom_themes() -> Vec<CustomThemeDto> {
    let dir = data_dir().join("themes");
    let _ = std::fs::create_dir_all(&dir);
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
    cash_ops::exec_cash_action(&ip, &action, &data_dir()).await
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

#[tauri::command]
async fn collect_cash_logs(app: AppHandle, ip: String) -> Result<String, String> {
    cash_ops::collect_cash_logs(&app, &ip, &data_dir()).await
}

#[tauri::command]
fn kb_get_layouts(model_hint: Option<String>) -> cash_ops::KbLayoutDto {
    cash_ops::kb_get_layouts(&data_dir(), model_hint.as_deref())
}

#[tauri::command]
fn kb_load_layout(stem: String) -> cash_ops::KbLayoutDto {
    cash_ops::kb_load_layout(&data_dir(), &stem)
}

#[tauri::command]
fn kb_save_layout(stem: String, buttons: Vec<cash_ops::KeyBtnDto>) -> Result<(), String> {
    cash_ops::kb_save_layout(&data_dir(), &stem, buttons)
}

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
            "document.documentElement.setAttribute('data-theme', {});",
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
        vnc_ops::ensure_x11vnc(&ip, 5900, &data_dir()).await?;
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
            "document.documentElement.setAttribute('data-theme', {});",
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

    let label = format!("db_{}", ip.replace('.', "_"));
    if let Some(win) = app.get_webview_window(&label) {
        let t = theme.unwrap_or_else(|| "light".into());
        let _ = win.eval(&format!(
            "document.documentElement.setAttribute('data-theme', {});",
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
    db_ops::list_databases(&ip, &data_dir()).await
}

#[tauri::command]
async fn db_list_tables(ip: String, database: String) -> Result<Vec<db_ops::DbTableDto>, String> {
    db_ops::list_tables(&ip, &database, &data_dir()).await
}

#[tauri::command]
async fn db_query(ip: String, database: String, sql: String) -> Result<db_ops::DbQueryResponse, String> {
    db_ops::run_query(&ip, &database, &sql, &data_dir()).await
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
    db_ops::table_meta(&ip, &database, &schema, &table, &data_dir()).await
}

#[tauri::command]
async fn db_foreign_keys(
    ip: String,
    database: String,
    schema: String,
    table: String,
) -> Result<Vec<db_ops::DbForeignKeyDto>, String> {
    db_ops::foreign_keys(&ip, &database, &schema, &table, &data_dir()).await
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
fn get_app_info() -> serde_json::Value {
    serde_json::json!({
        "name": "CashControl",
        "version": env!("CARGO_PKG_VERSION"),
        "engine": "Tauri v2 + Rust",
        "shots_dir": app_root().join("docs").join("screenshots").display().to_string()
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    cash_ops::append_app_log(&data_dir(), "app", "INFO", &format!("Запуск CashControl {}", env!("CARGO_PKG_VERSION")));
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
            collect_cash_logs,
            kb_get_layouts,
            kb_load_layout,
            kb_save_layout,
            kb_send_key,
            cmd_list_files,
            cmd_save_file,
            cmd_delete_file,
            open_commands_folder,
            open_data_folder,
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
            get_app_info
        ])
        .setup(|app| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_title(&format!("CashControl {}", env!("CARGO_PKG_VERSION")));
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running CashControl Tauri application");
}
