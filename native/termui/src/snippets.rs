use std::path::{Path, PathBuf};
use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub struct Snippet {
    pub id: String,
    pub title: String,
    pub group: String,
    pub command: String,
    pub auto_run: bool,
}

pub fn snippets_path(known_hosts: &Path) -> PathBuf {
    if let Some(dir) = known_hosts.parent() {
        if !dir.as_os_str().is_empty() && dir.file_name().and_then(|s| s.to_str()) == Some("data") {
            return dir.join("ssh_snippets.json");
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let root = if dir.file_name().and_then(|s| s.to_str()) == Some("bin") {
                dir.parent().unwrap_or(dir)
            } else {
                dir
            };
            return root.join("data").join("ssh_snippets.json");
        }
    }
    PathBuf::from("data").join("ssh_snippets.json")
}

fn default_snippets() -> Vec<Snippet> {
    vec![Snippet {
        id: "1".into(),
        title: "USB-устройства".into(),
        group: "Железо".into(),
        command: "lsusb".into(),
        auto_run: true,
    }]
}

pub fn load_snippets(path: &Path) -> Vec<Snippet> {
    if let Ok(raw) = std::fs::read_to_string(path) {
        if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw) {
            let mut out = Vec::new();
            for (idx, item) in arr.iter().enumerate() {
                let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
                let command = item.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
                if title.is_empty() || command.is_empty() {
                    continue;
                }
                let id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("{}", idx + 1));
                let group = item
                    .get("group")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Общие")
                    .trim()
                    .to_string();
                let auto_run = item.get("auto_run").and_then(|v| v.as_bool()).unwrap_or(true);
                out.push(Snippet {
                    id,
                    title: title.to_string(),
                    group: if group.is_empty() { "Общие".into() } else { group },
                    command: command.to_string(),
                    auto_run,
                });
            }
            return out;
        }
    }
    let defaults = default_snippets();
    let _ = save_snippets(path, &defaults);
    defaults
}

pub fn save_snippets(path: &Path, items: &[Snippet]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let arr: Vec<Value> = items
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "title": s.title,
                "group": s.group,
                "command": s.command,
                "auto_run": s.auto_run,
            })
        })
        .collect();
    let text = serde_json::to_string_pretty(&arr).unwrap_or_else(|_| "[]".into());
    std::fs::write(path, text)
}

pub fn expand_placeholders(cmd: &str, host: &str) -> String {
    cmd.replace("{{ip}}", host)
}
