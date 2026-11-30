//! Пользовательские команды касс (конструктор команд v3 → Rust).
//!
//! Форматы как в v3 (command_loader.py / command_editor.py):
//! - `*.toml` — `[command]` + `[[steps]]` (в т.ч. builtin reboot/restart);
//! - `*.json` — SSH-команды из редактора: последовательный список строк.
//!
//! Python-команды v3 сознательно не переносятся: файлы `.py` пропускаются
//! с записью в лог. Меню команд и редактор работают только с SSH-шагами.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::logging;

#[derive(Clone, Debug)]
pub struct Step {
    pub label: String,
    pub command: String,
    /// Обрыв соединения после шага ожидаем (reboot) — не ошибка.
    pub ignore_disconnect: bool,
    /// Неуспешный exit code шага не прерывает команду.
    pub allow_failure: bool,
}

#[derive(Clone, Debug)]
pub struct Command {
    pub name: String,
    pub description: String,
    pub requires_confirmation: bool,
    pub show_output: bool,
    pub timeout: u64,
    pub steps: Vec<Step>,
    /// Путь исходного файла (для отладки; в UI не показывается).
    #[allow(dead_code)]
    pub source: PathBuf,
    /// Builtin-команды v3 (TOML в корне commands/) — переживают reload.
    #[allow(dead_code)]
    pub is_builtin: bool,
}

impl Command {
    pub fn label(&self) -> String {
        if self.description.is_empty() {
            self.name.clone()
        } else {
            self.description.clone()
        }
    }
}

// ---------- загрузка ----------

#[derive(Deserialize)]
struct TomlFile {
    command: TomlMeta,
    #[serde(default)]
    steps: Vec<TomlStep>,
}

#[derive(Deserialize)]
struct TomlMeta {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    requires_confirmation: bool,
    #[serde(default = "default_true")]
    show_output: bool,
    #[serde(default = "default_timeout")]
    timeout: u64,
}

#[derive(Deserialize)]
struct TomlStep {
    #[serde(default)]
    label: String,
    #[serde(default)]
    command: String,
    #[serde(default)]
    ignore_disconnect: bool,
    #[serde(default)]
    allow_failure: bool,
}

fn default_true() -> bool {
    true
}
fn default_timeout() -> u64 {
    30
}

/// JSON-формат редактора v3 (command_editor.py to_dict).
#[derive(Serialize, Deserialize)]
pub struct JsonCommand {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_timeout")]
    pub timeout: u64,
    #[serde(default)]
    pub requires_confirmation: bool,
    #[serde(default = "default_true")]
    pub show_output: bool,
    #[serde(default = "default_type")]
    pub command_type: String,
    #[serde(default)]
    pub commands: Vec<String>,
}

fn default_type() -> String {
    "ssh".into()
}

pub fn commands_dir() -> PathBuf {
    crate::paths::app_root().join("commands")
}

/// Все команды каталога: TOML + JSON, отсортированы по описанию (паритет
/// меню v3: sorted by description). .py пропускаются с записью в лог.
pub fn load_all() -> Vec<Command> {
    let dir = commands_dir();
    let mut out = vec![];
    let Ok(entries) = std::fs::read_dir(&dir) else {
        logging::warn(
            "commands",
            &format!("каталог не читается: {}", dir.display()),
        );
        return out;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        match p.extension().and_then(|e| e.to_str()) {
            Some("toml") => match load_toml(&p) {
                Some(c) => out.push(c),
                None => logging::error("commands", &format!("битый TOML: {}", p.display())),
            },
            Some("json") => match load_json(&p) {
                Some(c) => out.push(c),
                None => logging::error("commands", &format!("битый JSON: {}", p.display())),
            },
            Some("py") => logging::info(
                "commands",
                &format!(
                    "{}: python-команды не поддерживаются — пропущен",
                    p.display()
                ),
            ),
            _ => {}
        }
    }
    out.sort_by(|a, b| {
        a.description
            .to_lowercase()
            .cmp(&b.description.to_lowercase())
    });
    logging::info("commands", &format!("загружено команд: {}", out.len()));
    out
}

fn load_toml(path: &Path) -> Option<Command> {
    let text = std::fs::read_to_string(path).ok()?;
    let file: TomlFile = toml::from_str(&text).ok()?;
    Some(Command {
        name: file.command.name,
        description: file.command.description,
        requires_confirmation: file.command.requires_confirmation,
        show_output: file.command.show_output,
        timeout: file.command.timeout,
        steps: file
            .steps
            .into_iter()
            .map(|s| Step {
                label: s.label,
                command: s.command,
                ignore_disconnect: s.ignore_disconnect,
                allow_failure: s.allow_failure,
            })
            .collect(),
        source: path.to_path_buf(),
        is_builtin: file.command.category == "builtin",
    })
}

fn load_json(path: &Path) -> Option<Command> {
    let text = std::fs::read_to_string(path).ok()?;
    let j: JsonCommand = serde_json::from_str(&text).ok()?;
    if j.command_type != "ssh" {
        logging::info(
            "commands",
            &format!(
                "{}: тип '{}' не поддерживается — пропущен",
                path.display(),
                j.command_type
            ),
        );
        return None;
    }
    Some(Command {
        name: j.name,
        description: j.description,
        requires_confirmation: j.requires_confirmation,
        show_output: j.show_output,
        timeout: j.timeout,
        steps: j
            .commands
            .into_iter()
            .filter(|l| !l.trim().is_empty())
            .map(|c| Step {
                label: c.clone(),
                command: c,
                ignore_disconnect: false,
                allow_failure: false,
            })
            .collect(),
        source: path.to_path_buf(),
        is_builtin: false,
    })
}

// ---------- сохранение (конструктор) ----------

/// Список JSON-файлов редактора: (путь, имя команды).
pub fn list_json_files() -> Vec<(PathBuf, String)> {
    let dir = commands_dir();
    let mut out = vec![];
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let name = load_json(&p).map(|c| c.name).unwrap_or_else(|| {
            p.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        out.push((p, name));
    }
    out
}

pub fn save_json(cmd: &JsonCommand, original: Option<&Path>) -> Result<PathBuf, String> {
    let name = cmd.name.trim();
    if name.is_empty() {
        return Err("Имя (ID) обязательно".into());
    }
    let stem = name.replace(' ', "_");
    let target = commands_dir().join(format!("{stem}.json"));
    // Переименование: старый файл (другое имя или путь) удаляем.
    if let Some(orig) = original {
        if orig != target {
            let _ = std::fs::remove_file(orig);
        }
    }
    let body = serde_json::to_string_pretty(cmd).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(commands_dir()).map_err(|e| e.to_string())?;
    std::fs::write(&target, body).map_err(|e| e.to_string())?;
    logging::info("commands", &format!("сохранено: {}", target.display()));
    Ok(target)
}

pub fn delete_json(path: &Path) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|e| e.to_string())?;
    logging::info("commands", &format!("удалено: {}", path.display()));
    Ok(())
}

pub fn load_json_file(path: &Path) -> Option<JsonCommand> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}
