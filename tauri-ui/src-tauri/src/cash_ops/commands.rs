use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::ssh_pool::connect_ssh;
fn resolve_cash_type(modules_xml: &str) -> &'static str {
    let low = modules_xml.to_ascii_lowercase();
            if low.contains("sco3") || low.contains("sco-v3") || low.contains("scov3") {
        "sco3"
    } else if low.contains("touch") {
        "touch"
    } else if low.contains("sco") {
        "sco"
    } else if low.contains("pos") {
        "pos"
    } else {
        "unknown"
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CustomCashTypeFile {
    cash_type: CustomCashTypeDef,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CustomCashTypeDef {
    id: String,
    #[allow(dead_code)]
    name: String,
    match_any: Vec<String>,
}

pub fn resolve_cash_type_dynamic(app_root: &Path, modules_xml: &str) -> String {
    let low = modules_xml.to_ascii_lowercase();
    let dir = app_root.join("cash_types");
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            if let Ok(raw) = std::fs::read_to_string(&p) {
                if let Ok(parsed) = toml::from_str::<CustomCashTypeFile>(&raw) {
                    let id = parsed.cash_type.id.trim();
                    if !id.is_empty()
                        && parsed
                            .cash_type
                            .match_any
                            .iter()
                            .any(|m| !m.is_empty() && low.contains(&m.to_ascii_lowercase()))
                    {
                        return id.to_string();
                    }
                }
            }
        }
    }
    resolve_cash_type(modules_xml).to_string()
}

#[derive(Serialize)]
pub struct UserCommandDto {
    pub id: String,
    pub description: String,
    pub requires_confirmation: bool,
    pub prompt_label: Option<String>,
    pub cash_types: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct TomlCmdFile {
    command: TomlCmdMeta,
    #[serde(default)]
    steps: Vec<TomlStep>,
}

#[derive(Serialize, Deserialize)]
struct TomlCmdMeta {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    requires_confirmation: bool,
}

#[derive(Serialize, Deserialize)]
struct TomlStep {
    command: String,
}

#[derive(Deserialize)]
struct JsonCmdFile {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    requires_confirmation: bool,
    #[serde(default)]
    commands: Vec<String>,
}

pub fn list_user_commands(app_root: &Path) -> Vec<UserCommandDto> {
    let dir = app_root.join("commands");
    let mut out = Vec::new();
        #[cfg(not(feature = "public"))]
    {
        out.push(UserCommandDto {
            id: "native:find_cashier".into(),
            description: "Найти кассира (по табельному номеру)".into(),
            requires_confirmation: false,
            prompt_label: Some("Введите табельный номер кассира:".into()),
            cash_types: vec![],
        });
        out.push(UserCommandDto {
            id: "native:fix_fito".into(),
            description: "Поправить FITO (макс. разрешение экрана)".into(),
            requires_confirmation: true,
            prompt_label: None,
            cash_types: vec!["pos".into()],
        });
        out.push(UserCommandDto {
            id: "native:delete_stuck_receipt".into(),
            description: "Удалить зависший чек (БД cash)".into(),
            requires_confirmation: false,
            prompt_label: None,
            cash_types: vec![],
        });
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let id = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if ext == "toml" {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = toml::from_str::<TomlCmdFile>(&raw) {
                    let desc = if parsed.command.description.is_empty() {
                        parsed.command.name
                    } else {
                        parsed.command.description
                    };
                    out.push(UserCommandDto {
                        id,
                        description: desc,
                        requires_confirmation: parsed.command.requires_confirmation,
                        prompt_label: None,
                        cash_types: vec![],
                    });
                }
            }
        } else if ext == "json" {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = serde_json::from_str::<JsonCmdFile>(&raw) {
                    let desc = if parsed.description.is_empty() {
                        parsed.name
                    } else {
                        parsed.description
                    };
                    out.push(UserCommandDto {
                        id,
                        description: desc,
                        requires_confirmation: parsed.requires_confirmation,
                        prompt_label: None,
                        cash_types: vec![],
                    });
                }
            }
        }
    }
    out
}

#[allow(unused_variables)]
pub async fn run_user_command(
    ip: &str,
    cmd_file: &str,
    user_input: Option<String>,
    cash_type: Option<String>,
    app_root: &Path,
    data_dir: &Path,
) -> Result<String, String> {
    match cmd_file {
                #[cfg(not(feature = "public"))]
        "native:find_cashier" => {
            return super::internal_native::native_find_cashier(ip, user_input.as_deref().unwrap_or(""), cash_type.as_deref().unwrap_or(""), data_dir).await;
        }
        #[cfg(not(feature = "public"))]
        "native:fix_fito" => {
            return super::internal_native::native_fix_fito(ip, cash_type.as_deref().unwrap_or(""), data_dir).await;
        }
        #[cfg(not(feature = "public"))]
        "native:delete_stuck_receipt" => {
            return super::internal_native::native_delete_stuck_receipt(ip, user_input.as_deref(), data_dir).await;
        }
        _ => {}
    }
    let path = app_root.join("commands").join(cmd_file);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let raw = std::fs::read_to_string(&path).map_err(|e| format!("Чтение команды: {e}"))?;
    let steps: Vec<String> = if ext == "toml" {
        let parsed: TomlCmdFile = toml::from_str(&raw).map_err(|e| format!("TOML: {e}"))?;
        parsed.steps.into_iter().map(|s| s.command).collect()
    } else if ext == "json" {
        let parsed: JsonCmdFile = serde_json::from_str(&raw).map_err(|e| format!("JSON: {e}"))?;
        parsed.commands
    } else {
        return Err("Неподдерживаемый формат команды".into());
    };
    if steps.is_empty() {
        return Err("В команде нет шагов".into());
    }
    let session = connect_ssh(ip, data_dir).await?;
    let mut output = Vec::new();
    for step in steps {
        let res = session.exec(&step, Some(Duration::from_secs(30))).await;
        match res {
            Ok(out) => {
                let so = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let se = String::from_utf8_lossy(&out.stderr).trim().to_string();
                output.push(format!("$ {step}
{so}{}", if se.is_empty() { String::new() } else { format!("
[stderr] {se}") }));
                if out.exit_code != 0 {
                    session.disconnect().await;
                    return Err(format!("Код {}:
{}", out.exit_code, output.join("

")));
                }
            }
            Err(e) => {
                session.disconnect().await;
                return Err(format!("Ошибка SSH: {e}"));
            }
        }
    }
    session.disconnect().await;
    Ok(output.join("

"))
}


#[derive(Serialize)]
pub struct CommandEditorItemDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub requires_confirmation: bool,
    pub steps: Vec<String>,
    pub format: String,
    pub builtin: bool,
}

#[derive(Deserialize)]
pub struct CommandSaveDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub requires_confirmation: bool,
    pub steps: Vec<String>,
}

pub fn cmd_list_files(app_root: &Path) -> Vec<CommandEditorItemDto> {
    let dir = app_root.join("commands");
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let id = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        let builtin = id.starts_with("_builtin_");
        if ext == "toml" {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = toml::from_str::<TomlCmdFile>(&raw) {
                    out.push(CommandEditorItemDto {
                        id,
                        name: parsed.command.name,
                        description: parsed.command.description,
                        requires_confirmation: parsed.command.requires_confirmation,
                        steps: parsed.steps.into_iter().map(|st| st.command).collect(),
                        format: "toml".into(),
                        builtin,
                    });
                }
            }
        } else if ext == "json" {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = serde_json::from_str::<JsonCmdFile>(&raw) {
                    out.push(CommandEditorItemDto {
                        id,
                        name: parsed.name,
                        description: parsed.description,
                        requires_confirmation: parsed.requires_confirmation,
                        steps: parsed.commands,
                        format: "json".into(),
                        builtin,
                    });
                }
            }
        }
    }
    out
}

pub fn cmd_save_file(app_root: &Path, dto: CommandSaveDto) -> Result<String, String> {
    let raw_id = dto.id.trim();
    if raw_id.is_empty() || raw_id.contains('/') || raw_id.contains('\\') || raw_id.contains("..") {
        return Err("Некорректное имя файла команды".into());
    }
    let file_name = if raw_id.ends_with(".toml") {
        raw_id.to_string()
    } else {
        format!("{}.toml", raw_id.trim_end_matches(".json"))
    };
    if file_name.starts_with("_builtin_") {
        return Err("Встроенные команды _builtin_* защищены от перезаписи".into());
    }
    let steps: Vec<TomlStep> = dto
        .steps
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|command| TomlStep { command })
        .collect();
    if steps.is_empty() {
        return Err("Добавьте хотя бы одну SSH-команду".into());
    }
    let file = TomlCmdFile {
        command: TomlCmdMeta {
            name: if dto.name.trim().is_empty() {
                file_name.trim_end_matches(".toml").to_string()
            } else {
                dto.name.trim().to_string()
            },
            description: dto.description.trim().to_string(),
            requires_confirmation: dto.requires_confirmation,
        },
        steps,
    };
    let dir = app_root.join("commands");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let body = toml::to_string_pretty(&file).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(&file_name), body).map_err(|e| e.to_string())?;
    Ok(file_name)
}

pub fn cmd_delete_file(app_root: &Path, id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
        return Err("Некорректное имя файла".into());
    }
    if id.starts_with("_builtin_") {
        return Err("Встроенные команды _builtin_* нельзя удалить".into());
    }
    let path = app_root.join("commands").join(id);
    if path.is_file() {
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}


