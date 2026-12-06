use std::path::Path;
#[cfg(not(feature = "public"))]
use std::time::Duration;

#[cfg(not(feature = "public"))]
use serde::{Deserialize, Serialize};

use super::settings::{load_conn_cfg, load_programs_cfg};
use super::ssh_pool::{
    detect_winscp_proto, winscp_hostkey_arg, winscp_url_encode,
};
#[cfg(not(feature = "public"))]
use super::ssh_pool::connect_ssh;
#[cfg(not(feature = "public"))]
use super::append_app_log;
#[cfg(windows)]
pub(crate) fn spawn_no_window(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000);
    cmd.spawn()
}

#[cfg(not(windows))]
pub(crate) fn spawn_no_window(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    cmd.spawn()
}

pub fn launch_terminal(
    ip: &str,
    theme: Option<&str>,
    app_root: &Path,
    data_dir: &Path,
) -> Result<String, String> {
    let prog = load_programs_cfg(data_dir);
    let ext = prog.ssh_client_path.trim();
    if !ext.is_empty() && Path::new(ext).is_file() {
        let (cfg, passwords) = load_conn_cfg(data_dir);
        let pw = passwords.first().cloned().unwrap_or_default();
        let mut cmd = std::process::Command::new(ext);
        let low = ext.to_ascii_lowercase();
        if low.contains("kitty") || low.contains("putty") {
            cmd.args(["-ssh", &format!("{}@{}", cfg.ssh_login, ip), "-P", &cfg.ssh_port.to_string()]);
            if !pw.is_empty() {
                cmd.args(["-pw", &pw]);
            }
            // Без -hostkey: kitty/putty подтверждают ключ сами (см.
            // kitty_hostkey_arg). Отпечаток из known_hosts им не скармливаем.
            // KiTTY в портативном режиме при ключе из реестра показывает
            // диалог «Host key is cached but in registry...»; флаг
            // автохранения гасит его (тихий перенос ключа в файл).
            // Только для KiTTY: putty на незнакомом ключе аргументов падает.
            if low.contains("kitty") {
                cmd.arg("-auto_store_sshkey");
            }
        } else {
            cmd.args([&format!("{}@{}", cfg.ssh_login, ip), "-p", &cfg.ssh_port.to_string()]);
        }
        spawn_no_window(&mut cmd)
            .map_err(|e| format!("Не удалось запустить внешний SSH-клиент: {e}"))?;
        return Ok(format!("{ip}: открыт внешний SSH-клиент"));
    }

    let exe_name = if cfg!(windows) { "cc-termui.exe" } else { "cc-termui" };
    let mut candidates = Vec::new();
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            candidates.push(dir.join(exe_name));
        }
    }
    candidates.push(app_root.join("bin").join(exe_name));
    candidates.push(app_root.join(exe_name));
    candidates.push(app_root.join("native").join("target").join("release").join(exe_name));
    candidates.push(app_root.join("native").join("target").join("debug").join(exe_name));

    let bin = candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            "Не найден cc-termui. Соберите его командой: cargo build --release -p cc-termui --manifest-path native/Cargo.toml".to_string()
        })?;

    let (cfg, _) = load_conn_cfg(data_dir);
    let known_hosts = data_dir.join("known_hosts");

    let mut cmd = std::process::Command::new(&bin);
    cmd.env("TERMUI_HOST", ip)
        .env("TERMUI_PORT", cfg.ssh_port.to_string())
        .env("TERMUI_LOGIN", &cfg.ssh_login)
        .env("TERMUI_KNOWN_HOSTS", &known_hosts)
        .env("TERMUI_DATA_DIR", data_dir)
        .env("TERMUI_THEME", theme.unwrap_or("vice-dark"));
    spawn_no_window(&mut cmd)
        .map_err(|e| format!("Не удалось запустить терминал: {e}"))?;

    Ok(format!("{ip}: открыт терминал"))
}


pub fn open_folder_in_explorer(dir: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(dir).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}
pub async fn launch_file_manager(
    ip: &str,
    theme: Option<&str>,
    app_root: &Path,
    data_dir: &Path,
) -> Result<String, String> {
    let prog = load_programs_cfg(data_dir);
    let ext = prog.winscp_path.trim();
    if !ext.is_empty() && Path::new(&ext).is_file() {
        let (cfg, passwords) = load_conn_cfg(data_dir);
        let pw = passwords.first().cloned().unwrap_or_default();
        let start = prog.file_manager_start_dir.trim();
        let proto = detect_winscp_proto(ip, data_dir).await;
        let url = if pw.is_empty() {
            format!("{}://{}@{}:{}{}", proto, cfg.ssh_login, ip, cfg.ssh_port, start)
        } else {
            format!(
                "{}://{}:{}@{}:{}{}",
                proto,
                winscp_url_encode(&cfg.ssh_login),
                winscp_url_encode(&pw),
                ip,
                cfg.ssh_port,
                start
            )
        };
        std::process::Command::new(ext)
            .arg("/browse")
            .args(winscp_hostkey_arg(ip, cfg.ssh_port, data_dir))
            .arg(&url)
            .spawn()
            .map_err(|e| format!("Не удалось запустить WinSCP: {e}"))?;
        return Ok(format!("{ip}: открыт WinSCP ({proto})"));
    }

    let exe_name = if cfg!(windows) { "cc-files.exe" } else { "cc-files" };
    let mut candidates = Vec::new();
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            candidates.push(dir.join(exe_name));
        }
    }
    candidates.push(app_root.join("bin").join(exe_name));
    candidates.push(app_root.join(exe_name));
    candidates.push(app_root.join("native").join("target").join("release").join(exe_name));
    candidates.push(app_root.join("native").join("target").join("debug").join(exe_name));

    let bin = candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            "Не найден cc-files. Соберите его командой: cargo build --release -p cc-files --manifest-path native/Cargo.toml".to_string()
        })?;

    let (cfg, _) = load_conn_cfg(data_dir);
    let files_data_dir = data_dir.join("files");

    let mut cmd = std::process::Command::new(&bin);
    cmd
        .env("CC_FILES_DATA_DIR", &files_data_dir)
        .env("CC_FILES_DATA_ROOT", data_dir)
        .env("CC_FILES_THEME", theme.unwrap_or("vice-dark"))
        .env("CC_FILES_HOST", ip)
        .env("CC_FILES_PORT", cfg.ssh_port.to_string())
        .env("CC_FILES_LOGIN", &cfg.ssh_login)
        .env("CC_FILES_START_DIR", &prog.file_manager_start_dir);
    spawn_no_window(&mut cmd)
        .map_err(|e| format!("Не удалось запустить файловый менеджер: {e}"))?;

    Ok(format!("{ip}: открыт файловый менеджер"))
}
#[cfg_attr(feature = "public", allow(dead_code))]
const KB_LAYOUTS: &[(&str, usize, usize, &str)] = &[
    ("csi_hengyu_s84e", 7, 12, "CSI Hengyu S84E"),
    ("vioteh_kb66", 6, 11, "Vioteh KB66"),
    ("hengyu_s78d", 6, 13, "Hengyu S78D"),
    ("hengyu_s78a", 6, 13, "Hengyu S78A"),
];

#[cfg(not(feature = "public"))]
const KB_ALIASES: &[(&str, &str)] = &[
    ("csikeys84", "csi_hengyu_s84e"),
    ("csikeys84e", "csi_hengyu_s84e"),
    ("s84e", "csi_hengyu_s84e"),
    ("s84", "csi_hengyu_s84e"),
    ("hengyus84", "csi_hengyu_s84e"),
    ("kb66", "vioteh_kb66"),
    ("vioteh", "vioteh_kb66"),
    ("s78d", "hengyu_s78d"),
    ("s78", "hengyu_s78d"),
    ("s78a", "hengyu_s78a"),
    ("hengyus78a", "hengyu_s78a"),
];

#[cfg(not(feature = "public"))]
const BUILTIN_S84E_JSON: &str = include_str!("../../../frontend/keyboard_layouts/csi_hengyu_s84e.json");
#[cfg(not(feature = "public"))]
const BUILTIN_S78A_JSON: &str = include_str!("../../../frontend/keyboard_layouts/hengyu_s78a.json");

#[cfg(not(feature = "public"))]
#[derive(Serialize, Deserialize, Clone)]
#[cfg(not(feature = "public"))]
pub struct KeyBtnDto {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub action: String,
}

#[cfg(not(feature = "public"))]
#[derive(Serialize)]
#[cfg(not(feature = "public"))]
pub struct KbModelInfoDto {
    pub stem: String,
    pub rows: usize,
    pub cols: usize,
    pub display_name: String,
}

#[cfg(not(feature = "public"))]
#[derive(Serialize)]
#[cfg(not(feature = "public"))]
pub struct KbLayoutDto {
    pub stem: String,
    pub rows: usize,
    pub cols: usize,
    pub display_name: String,
    pub buttons: Vec<KeyBtnDto>,
    pub models: Vec<KbModelInfoDto>,
}

#[cfg(not(feature = "public"))]
fn kb_normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

#[cfg(not(feature = "public"))]
fn kb_find_stem(model: &str) -> &'static str {
    if !model.is_empty() {
        let norm = kb_normalize(model);
        if let Some((_, stem)) = KB_ALIASES
            .iter()
            .filter(|(frag, _)| norm.contains(frag))
            .max_by_key(|(frag, _)| frag.len())
        {
            return stem;
        }
        for (stem, _, _, _) in KB_LAYOUTS {
            let clean = kb_normalize(stem);
            if norm == clean || clean.contains(&norm) || norm.contains(&clean) {
                return stem;
            }
        }
    }
    "csi_hengyu_s84e"
}

#[cfg(not(feature = "public"))]
fn kb_meta(stem: &str) -> (&'static str, usize, usize, &'static str) {
    KB_LAYOUTS
        .iter()
        .find(|(s, _, _, _)| *s == stem)
        .copied()
        .unwrap_or(("csi_hengyu_s84e", 7, 12, "CSI Hengyu S84E"))
}

#[cfg(not(feature = "public"))]
pub fn kb_load_layout(data_dir: &Path, stem: &str) -> KbLayoutDto {
    let (resolved_stem, rows, cols, display_name) = kb_meta(stem);
    let custom_path = data_dir.join("keyboard_layouts").join(format!("{resolved_stem}.json"));
    let mut buttons: Option<Vec<KeyBtnDto>> = std::fs::read_to_string(&custom_path)
        .ok()
        .and_then(|txt| serde_json::from_str(&txt).ok());

    if buttons.is_none() {
        let builtin = match resolved_stem {
            "csi_hengyu_s84e" => Some(BUILTIN_S84E_JSON),
            "hengyu_s78a" => Some(BUILTIN_S78A_JSON),
            _ => None,
        };
        buttons = builtin.and_then(|txt| serde_json::from_str(txt).ok());
    }

    let mut btns = buttons.unwrap_or_else(|| {
        (0..rows * cols)
            .map(|i| KeyBtnDto {
                name: format!("btn_{i}"),
                text: String::new(),
                action: String::new(),
            })
            .collect()
    });
    if btns.len() < rows * cols {
        for i in btns.len()..(rows * cols) {
            btns.push(KeyBtnDto {
                name: format!("btn_{i}"),
                text: String::new(),
                action: String::new(),
            });
        }
    }

    let models = KB_LAYOUTS
        .iter()
        .map(|(st, r, c, dn)| KbModelInfoDto {
            stem: (*st).to_string(),
            rows: *r,
            cols: *c,
            display_name: (*dn).to_string(),
        })
        .collect();

    KbLayoutDto {
        stem: resolved_stem.to_string(),
        rows,
        cols,
        display_name: display_name.to_string(),
        buttons: btns,
        models,
    }
}

#[cfg(not(feature = "public"))]
pub fn kb_get_layouts(data_dir: &Path, model_hint: Option<&str>) -> KbLayoutDto {
    let stem = kb_find_stem(model_hint.unwrap_or(""));
    kb_load_layout(data_dir, stem)
}

#[cfg(not(feature = "public"))]
pub fn kb_save_layout(data_dir: &Path, stem: &str, buttons: Vec<KeyBtnDto>) -> Result<(), String> {
    let (resolved_stem, _, _, _) = kb_meta(stem);
    let dir = data_dir.join("keyboard_layouts");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{resolved_stem}.json"));
    let body = serde_json::to_string_pretty(&buttons).map_err(|e| e.to_string())?;
    std::fs::write(path, body).map_err(|e| e.to_string())
}

#[cfg(not(feature = "public"))]
fn xdotool_key(name: &str) -> String {
    match name {
        "Space" => "space".into(),
        "Backspace" => "BackSpace".into(),
        "Tab" => "Tab".into(),
        "Enter" => "Return".into(),
        "Esc" => "Escape".into(),
        "Delete" => "Delete".into(),
        "Insert" => "Insert".into(),
        "Home" => "Home".into(),
        "End" => "End".into(),
        "PageUp" => "Page_Up".into(),
        "PageDown" => "Page_Down".into(),
        "Up" => "Up".into(),
        "Down" => "Down".into(),
        "Left" => "Left".into(),
        "Right" => "Right".into(),
        "Num+" => "KP_Add".into(),
        "Num-" => "KP_Subtract".into(),
        "Num*" => "KP_Multiply".into(),
        "Num/" => "KP_Divide".into(),
        "NumEnter" => "KP_Enter".into(),
        "[" => "bracketleft".into(),
        "]" => "bracketright".into(),
        "{" => "braceleft".into(),
        "}" => "braceright".into(),
        "=" => "equal".into(),
        "+" => "plus".into(),
        "-" => "minus".into(),
        "_" => "underscore".into(),
        ";" => "semicolon".into(),
        ":" => "colon".into(),
        "'" => "apostrophe".into(),
        "\"" => "quotedbl".into(),
        "`" => "grave".into(),
        "~" => "asciitilde".into(),
        "\\" => "backslash".into(),
        "|" => "bar".into(),
        "," => "comma".into(),
        "." => "period".into(),
        "/" => "slash".into(),
        "<" => "less".into(),
        ">" => "greater".into(),
        "?" => "question".into(),
        "!" => "exclam".into(),
        "@" => "at".into(),
        "#" => "numbersign".into(),
        "$" => "dollar".into(),
        "%" => "percent".into(),
        "^" => "asciicircum".into(),
        "&" => "ampersand".into(),
        "*" => "asterisk".into(),
        "(" => "parenleft".into(),
        ")" => "parenright".into(),
        other => other.to_string(),
    }
}

#[cfg(not(feature = "public"))]
fn build_xdotool_cmd(key_seq: &str) -> Option<String> {
    if key_seq.trim().is_empty() {
        return None;
    }
    let mut modifiers = Vec::new();
    let mut main_key = None;
    for part in key_seq.split('+') {
        match part.trim() {
            "Ctrl" => modifiers.push("Control"),
            "Alt" => modifiers.push("Alt"),
            "Shift" => modifiers.push("Shift"),
            "Win" => modifiers.push("Super"),
            p => main_key = Some(xdotool_key(p)),
        }
    }
    let main_key = main_key?;
    let mut parts: Vec<&str> = modifiers;
    parts.push(&main_key);
    Some(format!(
        "DISPLAY=:0 xdotool key --clearmodifiers {}",
        parts.join("+")
    ))
}

#[cfg(not(feature = "public"))]
pub async fn kb_send_key(ip: &str, action: &str, data_dir: &Path) -> Result<String, String> {
    let cmd = build_xdotool_cmd(action)
        .ok_or_else(|| "Пустое или некорректное действие клавиши".to_string())?;
    let session = connect_ssh(ip, data_dir).await?;
    let res = session.exec(&cmd, Some(Duration::from_secs(10))).await;
    session.disconnect().await;
    match res {
        Ok(out) if out.exit_code == 0 => {
            append_app_log(data_dir, "audit", "INFO", &format!("{ip}: клавиатура -> {action}"));
            Ok(format!("{ip}: отправлено {action}"))
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(format!("{ip}: xdotool код {} ({err})", out.exit_code))
        }
        Err(e) => Err(format!("{ip}: ошибка отправки клавиши — {e}")),
    }
}

