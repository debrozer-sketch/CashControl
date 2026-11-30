//! Профили подключений, известные хосты, состояние сессии (вкладки).
//! Пароли на диск НЕ пишутся: хост приложения даёт `SecretStore`
//! (по умолчанию — только память процесса).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProfileKind {
    #[default]
    Sftp,
    Demo,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AuthKind {
    #[default]
    Password,
    Key,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: ProfileKind,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub auth: AuthKind,
    #[serde(default)]
    pub key_path: String,
    #[serde(default)]
    pub start_dir: String,
    #[serde(default)]
    pub favorites: Vec<String>,
}

fn default_port() -> u16 {
    22
}

pub fn read_json<T: for<'de> Deserialize<'de>>(p: &Path) -> Option<T> {
    let s = std::fs::read_to_string(p).ok()?;
    serde_json::from_str(s.strip_prefix('\u{feff}').unwrap_or(&s)).ok()
}

/// Запись через временный файл + rename: оборванная запись не портит настройки.
pub fn write_json<T: Serialize>(p: &Path, v: &T) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(v).map_err(std::io::Error::other)?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, p)
}

pub struct Profiles {
    path: PathBuf,
    pub list: Vec<Profile>,
}

impl Profiles {
    pub fn load(dir: &Path) -> Profiles {
        let path = dir.join("profiles.json");
        Profiles {
            list: read_json(&path).unwrap_or_default(),
            path,
        }
    }
    pub fn save(&self) {
        if let Err(e) = write_json(&self.path, &self.list) {
            log::warn!("профили не сохранены: {e}");
        }
    }
    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.list.iter().find(|p| p.id == id)
    }
    pub fn new_id(&self, name: &str) -> String {
        let base: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        let base = if base.is_empty() {
            "site".to_string()
        } else {
            base
        };
        let mut id = base.clone();
        let mut n = 2;
        while self.list.iter().any(|p| p.id == id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    }
    /// Добавить или обновить (по id).
    pub fn upsert(&mut self, p: Profile) {
        match self.list.iter_mut().find(|x| x.id == p.id) {
            Some(x) => *x = p,
            None => self.list.push(p),
        }
        self.save();
    }
    pub fn remove(&mut self, id: &str) {
        self.list.retain(|p| p.id != id);
        self.save();
    }
    pub fn add_favorite(&mut self, id: &str, path: &str) {
        if let Some(p) = self.list.iter_mut().find(|p| p.id == id) {
            if !p.favorites.iter().any(|f| f == path) {
                p.favorites.push(path.to_string());
            }
        }
        self.save();
    }
    pub fn remove_favorite(&mut self, id: &str, path: &str) {
        if let Some(p) = self.list.iter_mut().find(|p| p.id == id) {
            p.favorites.retain(|f| f != path);
        }
        self.save();
    }
}

// ---------- секреты ----------

pub trait SecretStore: Send + Sync {
    fn get(&self, profile_id: &str) -> Option<String>;
    fn set(&self, profile_id: &str, secret: Option<String>);
}

#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);

impl SecretStore for MemorySecrets {
    fn get(&self, id: &str) -> Option<String> {
        self.0.lock().unwrap().get(id).cloned()
    }
    fn set(&self, id: &str, secret: Option<String>) {
        let mut g = self.0.lock().unwrap();
        match secret {
            Some(s) => {
                g.insert(id.to_string(), s);
            }
            None => {
                g.remove(id);
            }
        }
    }
}

// ---------- known_hosts ----------
//
// Ключи хостов с версии адаптера cc-ssh хранит ядро cc-ssh в формате
// OpenSSH known_hosts (один файл с основным приложением). Здесь остаётся
// только контракт вопроса пользователю — см. crate::sftp.

// ---------- сессия ----------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SavedTab {
    /// None — локальный ПК
    pub profile: Option<String>,
    pub path: String,
    #[serde(default)]
    pub sort: String,
    #[serde(default = "yes")]
    pub asc: bool,
    #[serde(default)]
    pub show_hidden: bool,
    #[serde(default)]
    pub filter: String,
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SavedSession {
    pub zones: [Vec<SavedTab>; 2],
    pub active: [usize; 2],
    pub active_zone: usize,
    #[serde(default = "half")]
    pub split: f32,
}

fn half() -> f32 {
    0.5
}

pub fn load_session(dir: &Path) -> Option<SavedSession> {
    read_json(&dir.join("session.json"))
}

pub fn save_session(dir: &Path, s: &SavedSession) {
    if let Err(e) = write_json(&dir.join("session.json"), s) {
        log::warn!("сессия не сохранена: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_roundtrip_and_ids() {
        let d = tempfile::tempdir().unwrap();
        let mut p = Profiles::load(d.path());
        assert!(p.list.is_empty());
        let id = p.new_id("Касса 1");
        assert_eq!(id, "касса-1");
        p.upsert(Profile {
            id: id.clone(),
            name: "Касса 1".into(),
            host: "10.0.0.1".into(),
            user: "tc".into(),
            port: 22,
            ..Default::default()
        });
        assert_eq!(p.new_id("Касса 1"), "касса-1-2");
        p.add_favorite(&id, "/var/log");
        p.add_favorite(&id, "/var/log");
        let q = Profiles::load(d.path());
        assert_eq!(q.list.len(), 1);
        assert_eq!(q.get(&id).unwrap().favorites, vec!["/var/log"]);
        assert!(!std::fs::read_to_string(d.path().join("profiles.json"))
            .unwrap()
            .contains("\"password\":"));
        p.remove(&id);
        assert!(Profiles::load(d.path()).list.is_empty());
    }

    #[test]
    fn session_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let s = SavedSession {
            zones: [
                vec![SavedTab {
                    profile: None,
                    path: "C:/".into(),
                    sort: "name".into(),
                    asc: true,
                    ..Default::default()
                }],
                vec![],
            ],
            active: [0, 0],
            active_zone: 1,
            split: 0.4,
        };
        save_session(d.path(), &s);
        assert_eq!(load_session(d.path()), Some(s));
        std::fs::write(d.path().join("session.json"), "{oops").unwrap();
        assert_eq!(load_session(d.path()), None);
    }
}
