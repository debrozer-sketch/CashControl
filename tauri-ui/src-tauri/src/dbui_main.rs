#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use tauri::{WebviewUrl, WebviewWindowBuilder};

use cashcontrol_tauri_lib::{db_ops, CustomThemeDto};

fn dbui_data_dir() -> PathBuf {
    if let Ok(p) = std::env::var("DBUI_DATA_DIR") {
        let pb = PathBuf::from(p.trim());
        if !pb.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(&pb);
            return pb;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let root = if dir.file_name().and_then(|s| s.to_str()) == Some("bin") {
                dir.parent().unwrap_or(dir)
            } else {
                dir
            };
            let d = root.join("data");
            let _ = std::fs::create_dir_all(&d);
            return d;
        }
    }
    PathBuf::from("data")
}

#[tauri::command]
async fn db_list_databases(session_id: String, ip: String) -> Result<Vec<String>, String> {
    db_ops::list_databases(Some(&session_id), &ip, &dbui_data_dir()).await
}

#[tauri::command]
async fn db_list_tables(
    session_id: String,
    ip: String,
    database: String,
) -> Result<Vec<db_ops::DbTableDto>, String> {
    db_ops::list_tables(Some(&session_id), &ip, &database, &dbui_data_dir()).await
}

#[tauri::command]
async fn db_query(
    session_id: String,
    ip: String,
    database: String,
    sql: String,
) -> Result<db_ops::DbQueryResponse, String> {
    db_ops::run_query(Some(&session_id), &ip, &database, &sql, &dbui_data_dir()).await
}

#[tauri::command]
async fn db_update_cell(
    session_id: String,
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
        Some(&session_id),
        &ip,
        &database,
        &schema,
        &table,
        &column,
        new_value,
        &pk_column,
        pk_value,
        &dbui_data_dir(),
    )
    .await
}

#[tauri::command]
async fn db_table_meta(
    session_id: String,
    ip: String,
    database: String,
    schema: String,
    table: String,
) -> Result<db_ops::DbTableMetaDto, String> {
    db_ops::table_meta(Some(&session_id), &ip, &database, &schema, &table, &dbui_data_dir()).await
}

#[tauri::command]
async fn db_foreign_keys(
    session_id: String,
    ip: String,
    database: String,
    schema: String,
    table: String,
) -> Result<Vec<db_ops::DbForeignKeyDto>, String> {
    db_ops::foreign_keys(Some(&session_id), &ip, &database, &schema, &table, &dbui_data_dir()).await
}

#[tauri::command]
async fn db_insert_row(
    session_id: String,
    ip: String,
    database: String,
    schema: String,
    table: String,
    columns: Vec<String>,
    values: Vec<Option<String>>,
) -> Result<u64, String> {
    db_ops::insert_row(
        Some(&session_id),
        &ip,
        &database,
        &schema,
        &table,
        columns,
        values,
        &dbui_data_dir(),
    )
    .await
}

#[tauri::command]
async fn db_delete_rows(
    session_id: String,
    ip: String,
    database: String,
    schema: String,
    table: String,
    pk_column: String,
    pk_values: Vec<String>,
) -> Result<u64, String> {
    db_ops::delete_rows(
        Some(&session_id),
        &ip,
        &database,
        &schema,
        &table,
        &pk_column,
        pk_values,
        &dbui_data_dir(),
    )
    .await
}

#[tauri::command]
fn db_close_session(session_id: String) {
    db_ops::close_session(&session_id);
}

#[tauri::command]
fn list_custom_themes() -> Vec<CustomThemeDto> {
    cashcontrol_tauri_lib::load_custom_themes_from(&dbui_data_dir())
}

fn load_saved_hosts_list() -> (PathBuf, Vec<serde_json::Value>) {
    let path = dbui_data_dir().join("hosts.json");
    cc_core::data_store::migrate_legacy_hosts(&path);
    let list = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    (path, list)
}

#[tauri::command]
fn db_set_connection(
    session_id: String,
    ip: String,
    port: u16,
    login: String,
    password: String,
    persist: Option<bool>,
) -> Result<(), String> {
    let clean_ip = ip.trim().to_string();
    if clean_ip.is_empty() {
        return Err("Укажите IP / хост".into());
    }
    db_ops::set_custom_connection(&session_id, &clean_ip, port, login.trim(), &password);

    if persist == Some(false) {
        return Ok(());
    }
    let path = dbui_data_dir().join("hosts.json");
    let extra = serde_json::json!({ "db_port": port, "db_login": login.trim() });
    cc_core::data_store::upsert_host(&path, &clean_ip, Some(&extra))
        .map_err(|e| format!("Не удалось сохранить хост: {e}"))?;
    Ok(())
}

#[tauri::command]
fn db_list_saved_hosts() -> Vec<serde_json::Value> {
    let (_path, list) = load_saved_hosts_list();
    list
}

fn main() {
    #[cfg(windows)]
    if !cashcontrol_tauri_lib::webview_check::ensure_webview2_runtime() {
        cashcontrol_tauri_lib::webview_check::show_webview2_missing_dialog("CashControl DB Viewer");
        return;
    }

    let data = dbui_data_dir();

    // Отдельный профиль WebView2 для cc-dbui, чтобы не конфликтовать с основным CashControl.exe
    #[cfg(windows)]
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
        let wv = data.join("webview_db");
        if std::fs::create_dir_all(&wv).is_ok() {
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", wv);
        }
    }

    let ip = std::env::var("DBUI_IP").unwrap_or_default();
    let theme = std::env::var("DBUI_THEME").unwrap_or_else(|_| "light".into());
    let title = if ip.trim().is_empty() {
        "CashControl DB — Новое подключение".to_string()
    } else {
        format!("PostgreSQL — {ip}")
    };

    tauri::Builder::default()
        .setup(move |app| {
            let init_json = serde_json::json!({
                "view": "db",
                "ip": ip,
                "theme": theme,
            })
            .to_string();
            let init_script = format!("window.__CC_INIT__ = {init_json};");
            WebviewWindowBuilder::new(app, "db_window", WebviewUrl::App("index.html".into()))
                .title(title)
                .inner_size(1120.0, 720.0)
                .min_inner_size(760.0, 500.0)
                .initialization_script(&init_script)
                .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            db_list_databases,
            db_list_tables,
            db_query,
            db_update_cell,
            db_table_meta,
            db_foreign_keys,
            db_insert_row,
            db_delete_rows,
            db_set_connection,
            db_close_session,
            db_list_saved_hosts,
            list_custom_themes,
        ])
        .run(tauri::generate_context!())
        .expect("cc-dbui run error");
}
