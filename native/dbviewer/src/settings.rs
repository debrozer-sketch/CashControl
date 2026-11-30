//! storage.py: JSON-файлы настроек в каталоге данных.
//! Чтение — любое исключение молча в default; запись — ошибка в warning.

use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

use crate::format::py_dumps_indent;

pub fn load_json(dir: &Path, name: &str) -> Option<Value> {
    let s = std::fs::read_to_string(dir.join(name)).ok()?;
    serde_json::from_str(s.strip_prefix('\u{feff}').unwrap_or(&s)).ok()
}

pub fn save_json(dir: &Path, name: &str, v: &Value) {
    let text = py_dumps_indent(v, 1);
    if let Err(e) = std::fs::write(dir.join(name), text) {
        log::warn!("Настройки просмотра БД не сохранены ({name}): {e}");
    }
}

pub struct Settings {
    pub dir: PathBuf,
}

impl Settings {
    pub fn history(&self) -> Vec<String> {
        match load_json(&self.dir, "query_history.json") {
            Some(Value::Array(a)) => a
                .into_iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
            _ => vec![],
        }
    }
    pub fn save_history(&self, h: &[String]) {
        save_json(
            &self.dir,
            "query_history.json",
            &Value::Array(h.iter().cloned().map(Value::String).collect()),
        );
    }
    /// Закладки: порядок вставки сохраняется (имя -> SQL).
    pub fn bookmarks(&self) -> Vec<(String, String)> {
        match load_json(&self.dir, "saved_queries.json") {
            Some(Value::Object(m)) => m
                .into_iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
                .collect(),
            _ => vec![],
        }
    }
    pub fn save_bookmarks(&self, b: &[(String, String)]) {
        let mut m = Map::new();
        for (k, v) in b {
            m.insert(k.clone(), Value::String(v.clone()));
        }
        save_json(&self.dir, "saved_queries.json", &Value::Object(m));
    }
    pub fn confirm_write(&self) -> bool {
        match load_json(&self.dir, "sql_console.json") {
            Some(Value::Object(m)) => m
                .get("confirm_write")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            _ => true,
        }
    }
    pub fn save_confirm_write(&self, on: bool) {
        // остальные ключи файла сохраняются
        let mut m = match load_json(&self.dir, "sql_console.json") {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        m.insert("confirm_write".into(), Value::Bool(on));
        save_json(&self.dir, "sql_console.json", &Value::Object(m));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_defaults() {
        let d = tempfile::tempdir().unwrap();
        let s = Settings {
            dir: d.path().to_path_buf(),
        };
        assert!(s.history().is_empty());
        assert!(s.confirm_write());
        s.save_history(&["select 1".into(), "привет".into()]);
        assert_eq!(s.history(), vec!["select 1", "привет"]);
        s.save_bookmarks(&[("б".into(), "select 2".into()), ("a".into(), "x".into())]);
        assert_eq!(s.bookmarks()[0].0, "б");
        s.save_confirm_write(false);
        assert!(!s.confirm_write());
        std::fs::write(d.path().join("query_history.json"), "{broken").unwrap();
        assert!(s.history().is_empty());
    }
}
