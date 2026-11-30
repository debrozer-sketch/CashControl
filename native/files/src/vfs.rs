//! Абстракция файловых систем: локальная, SFTP, демо в памяти.
//! Потоковый ввод-вывод (не «файл целиком в память»), ошибки с типом.

use std::pin::Pin;
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncWrite};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    /// unix-секунды UTC
    pub modified: i64,
    /// unix-права (rwx...), если источник их знает
    pub mode: Option<u32>,
    pub owner: Option<String>,
    /// символическая ссылка указывает на каталог
    pub link_to_dir: bool,
}

impl Entry {
    pub fn file(name: &str, size: u64, modified: i64) -> Entry {
        Entry {
            name: name.into(),
            kind: EntryKind::File,
            size,
            modified,
            mode: None,
            owner: None,
            link_to_dir: false,
        }
    }
    pub fn dir(name: &str, modified: i64) -> Entry {
        Entry {
            name: name.into(),
            kind: EntryKind::Dir,
            size: 0,
            modified,
            mode: None,
            owner: None,
            link_to_dir: false,
        }
    }
    /// Папка для навигации: каталог или ссылка на каталог.
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir || (self.kind == EntryKind::Symlink && self.link_to_dir)
    }
    pub fn is_hidden(&self) -> bool {
        self.name.starts_with('.')
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrKind {
    NotFound,
    Permission,
    Exists,
    Disconnected,
    Cancelled,
    NotEmpty,
    Other,
}

#[derive(Clone, Debug)]
pub struct FsError {
    pub kind: ErrKind,
    pub msg: String,
}

impl FsError {
    pub fn new(kind: ErrKind, msg: impl Into<String>) -> Self {
        FsError {
            kind,
            msg: msg.into(),
        }
    }
    pub fn other(msg: impl Into<String>) -> Self {
        Self::new(ErrKind::Other, msg)
    }
    pub fn cancelled() -> Self {
        Self::new(ErrKind::Cancelled, "Операция отменена")
    }
}

impl std::fmt::Display for FsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}
impl std::error::Error for FsError {}

pub type FsResult<T> = Result<T, FsError>;

pub type Reader = Pin<Box<dyn AsyncRead + Send>>;
pub type Writer = Pin<Box<dyn AsyncWrite + Send>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Local,
    Sftp,
    Demo,
}

#[async_trait::async_trait]
pub trait FsSource: Send + Sync {
    fn kind(&self) -> SourceKind;
    /// Идентификатор соединения: одинаков у двух вкладок на один сервер.
    fn id(&self) -> String;
    /// Человеческое имя для заголовков.
    fn label(&self) -> String;

    /// Стартовый каталог (домашний).
    async fn home(&self) -> FsResult<String>;
    async fn list(&self, path: &str) -> FsResult<Vec<Entry>>;
    async fn stat(&self, path: &str) -> FsResult<Entry>;
    async fn mkdir(&self, path: &str) -> FsResult<()>;
    async fn remove_file(&self, path: &str) -> FsResult<()>;
    /// Пустой каталог.
    async fn remove_dir(&self, path: &str) -> FsResult<()>;
    async fn rename(&self, from: &str, to: &str) -> FsResult<()>;
    async fn open_read(&self, path: &str, offset: u64) -> FsResult<Reader>;
    /// `truncate` — создать/обнулить; иначе дозапись с `offset` (докачка).
    async fn open_write(&self, path: &str, offset: u64, truncate: bool) -> FsResult<Writer>;
    async fn set_mtime(&self, _path: &str, _unix: i64) -> FsResult<()> {
        Ok(())
    }
    async fn chmod(&self, _path: &str, _mode: u32) -> FsResult<()> {
        Err(FsError::other(
            "Изменение прав не поддерживается этим источником",
        ))
    }
    /// Корни верхнего уровня (диски для локальной Windows); пусто — один корень `/`.
    async fn roots(&self) -> Vec<String> {
        vec![]
    }
    /// Освободить сетевые ресурсы.
    async fn close(&self) {}
    fn is_alive(&self) -> bool {
        true
    }
}

pub type Source = Arc<dyn FsSource>;

/// Сортировка имён «по-человечески»: `file2` < `file10`, регистр не важен.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (la, lb) = (a.to_lowercase(), b.to_lowercase());
    let (mut ia, mut ib) = (la.chars().peekable(), lb.chars().peekable());
    loop {
        match (ia.peek().copied(), ib.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(ca), Some(cb)) => {
                if ca.is_ascii_digit() && cb.is_ascii_digit() {
                    let mut na = String::new();
                    while let Some(c) = ia.peek().copied().filter(|c| c.is_ascii_digit()) {
                        na.push(c);
                        ia.next();
                    }
                    let mut nb = String::new();
                    while let Some(c) = ib.peek().copied().filter(|c| c.is_ascii_digit()) {
                        nb.push(c);
                        ib.next();
                    }
                    let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                    let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                    if o != std::cmp::Ordering::Equal {
                        return o;
                    }
                } else {
                    if ca != cb {
                        return ca.cmp(&cb);
                    }
                    ia.next();
                    ib.next();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::*;

    #[test]
    fn natural_order() {
        assert_eq!(natural_cmp("file2", "file10"), Less);
        assert_eq!(natural_cmp("File2", "file2"), Less);
        assert_eq!(natural_cmp("a", "B"), Less);
        assert!(natural_cmp("a01", "a1").is_ne());
        assert_eq!(natural_cmp("x", "x"), Equal);
        assert_eq!(natural_cmp("log9.txt", "log10.txt"), Less);
        assert_eq!(natural_cmp("", "a"), Less);
    }
}
