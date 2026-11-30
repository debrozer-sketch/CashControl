//! Демо-источник в памяти: «кассовый сервер» для проверки без сети и в тестах.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};

use tokio::io::AsyncWrite;

use crate::path;
use crate::vfs::*;

#[derive(Clone, Debug)]
struct Node {
    is_dir: bool,
    modified: i64,
    mode: u32,
    data: Vec<u8>,
}

pub struct DemoFs {
    name: String,
    nodes: Arc<RwLock<BTreeMap<String, Node>>>,
}

impl DemoFs {
    pub fn empty(name: &str) -> Arc<Self> {
        let mut m = BTreeMap::new();
        m.insert(
            "/".to_string(),
            Node {
                is_dir: true,
                modified: 1_740_000_000,
                mode: 0o755,
                data: vec![],
            },
        );
        Arc::new(DemoFs {
            name: name.into(),
            nodes: Arc::new(RwLock::new(m)),
        })
    }

    /// Дерево `/home/tc/crystal-cash/{logs,config,storage}`.
    pub fn cash_server(name: &str, seed: i64) -> Arc<Self> {
        let fs = Self::empty(name);
        let base = 1_740_000_000 + seed * 3600;
        for d in [
            "/home",
            "/home/tc",
            "/home/tc/crystal-cash",
            "/home/tc/crystal-cash/logs",
            "/home/tc/crystal-cash/logs/archive",
            "/home/tc/crystal-cash/config",
            "/home/tc/crystal-cash/storage",
            "/home/tc/crystal-cash/storage/shifts",
        ] {
            fs.put(d, true, base, &[]);
        }
        let files: &[(&str, usize, i64)] = &[
            ("README.txt", 2480, 14),
            ("version.manifest", 1120, 10),
            ("crystal-pos.service", 3840, 9),
            ("config/cashdesk.toml", 8420, 5),
            ("config/fiscal.toml", 3100, 5),
            ("config/printer.toml", 1800, 4),
            ("logs/pos.log", 120_000, 0),
            ("logs/fiscal.log", 64_000, 1),
            ("logs/errors.log", 9_300, 1),
            ("logs/archive/pos-2025-02-17.log.gz", 40_000, 3),
            ("logs/archive/pos-2025-02-18.log.gz", 42_500, 2),
            ("storage/receipts.db", 200_000, 0),
            ("storage/shifts/shift-0412.json", 14_400, 2),
            ("storage/shifts/shift-0413.json", 15_800, 1),
        ];
        for (rel, size, days) in files {
            let data: Vec<u8> = (0..*size)
                .map(|i| b"crystal cash demo data\n"[i % 23])
                .collect();
            fs.put(
                &format!("/home/tc/crystal-cash/{rel}"),
                false,
                base - days * 86_400,
                &data,
            );
        }
        fs
    }

    pub fn put(&self, p: &str, is_dir: bool, modified: i64, data: &[u8]) {
        let p = path::normalize(p);
        self.nodes.write().unwrap().insert(
            p,
            Node {
                is_dir,
                modified,
                mode: if is_dir { 0o755 } else { 0o644 },
                data: data.to_vec(),
            },
        );
    }

    pub fn read_all(&self, p: &str) -> Option<Vec<u8>> {
        self.nodes
            .read()
            .unwrap()
            .get(&path::normalize(p))
            .filter(|n| !n.is_dir)
            .map(|n| n.data.clone())
    }

    pub fn exists(&self, p: &str) -> bool {
        self.nodes.read().unwrap().contains_key(&path::normalize(p))
    }
}

fn entry(name: &str, n: &Node) -> Entry {
    Entry {
        name: name.into(),
        kind: if n.is_dir {
            EntryKind::Dir
        } else {
            EntryKind::File
        },
        size: if n.is_dir { 0 } else { n.data.len() as u64 },
        modified: n.modified,
        mode: Some(n.mode),
        owner: Some("tc".into()),
        link_to_dir: false,
    }
}

struct MemWriter {
    path: String,
    buf: Vec<u8>,
    nodes: Arc<RwLock<BTreeMap<String, Node>>>,
    mode: u32,
}

impl MemWriter {
    fn commit(&self) {
        let mut g = self.nodes.write().unwrap();
        let prev = g
            .get(&self.path)
            .map(|n| n.modified)
            .unwrap_or(1_740_000_000);
        g.insert(
            self.path.clone(),
            Node {
                is_dir: false,
                modified: prev,
                mode: self.mode,
                data: self.buf.clone(),
            },
        );
    }
}

impl AsyncWrite for MemWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.buf.extend_from_slice(b);
        Poll::Ready(Ok(b.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.commit();
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.commit();
        Poll::Ready(Ok(()))
    }
}

#[async_trait::async_trait]
impl FsSource for DemoFs {
    fn kind(&self) -> SourceKind {
        SourceKind::Demo
    }
    fn id(&self) -> String {
        format!("demo://{}", self.name)
    }
    fn label(&self) -> String {
        self.name.clone()
    }
    async fn home(&self) -> FsResult<String> {
        Ok("/home/tc/crystal-cash".into())
    }

    async fn list(&self, p: &str) -> FsResult<Vec<Entry>> {
        let np = path::normalize(p);
        let g = self.nodes.read().unwrap();
        match g.get(&np) {
            None => {
                return Err(FsError::new(
                    ErrKind::NotFound,
                    format!("Не удалось открыть папку: «{p}» не найден"),
                ))
            }
            Some(n) if !n.is_dir => {
                return Err(FsError::other(format!("«{p}» не является папкой")))
            }
            _ => {}
        }
        Ok(g.iter()
            .filter(|(k, _)| k.as_str() != np && path::parent(k).as_deref() == Some(np.as_str()))
            .map(|(k, n)| entry(&path::file_name(k).unwrap_or_default(), n))
            .collect())
    }

    async fn stat(&self, p: &str) -> FsResult<Entry> {
        let np = path::normalize(p);
        let g = self.nodes.read().unwrap();
        g.get(&np)
            .map(|n| entry(&path::file_name(&np).unwrap_or_else(|| "/".into()), n))
            .ok_or_else(|| FsError::new(ErrKind::NotFound, format!("«{p}» не найден")))
    }

    async fn mkdir(&self, p: &str) -> FsResult<()> {
        let np = path::normalize(p);
        let mut g = self.nodes.write().unwrap();
        if g.contains_key(&np) {
            return Err(FsError::new(
                ErrKind::Exists,
                format!("Не удалось создать папку: «{p}» уже существует"),
            ));
        }
        match path::parent(&np).and_then(|pp| g.get(&pp).cloned()) {
            Some(n) if n.is_dir => {}
            _ => {
                return Err(FsError::new(
                    ErrKind::NotFound,
                    "Не удалось создать папку: родитель не найден",
                ))
            }
        }
        g.insert(
            np,
            Node {
                is_dir: true,
                modified: 1_740_000_000,
                mode: 0o755,
                data: vec![],
            },
        );
        Ok(())
    }

    async fn remove_file(&self, p: &str) -> FsResult<()> {
        let np = path::normalize(p);
        let mut g = self.nodes.write().unwrap();
        match g.get(&np) {
            None => Err(FsError::new(
                ErrKind::NotFound,
                format!("Не удалось удалить файл: «{p}» не найден"),
            )),
            Some(n) if n.is_dir => Err(FsError::other(format!("«{p}» — папка"))),
            _ => {
                g.remove(&np);
                Ok(())
            }
        }
    }

    async fn remove_dir(&self, p: &str) -> FsResult<()> {
        let np = path::normalize(p);
        let mut g = self.nodes.write().unwrap();
        let prefix = format!("{}/", np.trim_end_matches('/'));
        if g.keys().any(|k| k.starts_with(&prefix)) {
            return Err(FsError::new(
                ErrKind::NotEmpty,
                format!("Не удалось удалить папку: «{p}» не пуста"),
            ));
        }
        match g.get(&np) {
            None => Err(FsError::new(
                ErrKind::NotFound,
                format!("Не удалось удалить папку: «{p}» не найдена"),
            )),
            Some(n) if !n.is_dir => Err(FsError::other(format!("«{p}» — файл"))),
            _ => {
                g.remove(&np);
                Ok(())
            }
        }
    }

    async fn rename(&self, from: &str, to: &str) -> FsResult<()> {
        let (a, b) = (path::normalize(from), path::normalize(to));
        let mut g = self.nodes.write().unwrap();
        if !g.contains_key(&a) {
            return Err(FsError::new(
                ErrKind::NotFound,
                format!("Не удалось переименовать: «{from}» не найден"),
            ));
        }
        if g.contains_key(&b) {
            return Err(FsError::new(
                ErrKind::Exists,
                format!("Не удалось переименовать: «{to}» уже существует"),
            ));
        }
        let pref = format!("{}/", a);
        let moved: Vec<String> = g
            .keys()
            .filter(|k| **k == a || k.starts_with(&pref))
            .cloned()
            .collect();
        for k in moved {
            let n = g.remove(&k).unwrap();
            g.insert(format!("{b}{}", &k[a.len()..]), n);
        }
        Ok(())
    }

    async fn open_read(&self, p: &str, offset: u64) -> FsResult<Reader> {
        let data = self.read_all(p).ok_or_else(|| {
            FsError::new(
                ErrKind::NotFound,
                format!("Не удалось открыть файл: «{p}» не найден"),
            )
        })?;
        let mut c = Cursor::new(data);
        c.set_position(offset);
        Ok(Box::pin(c))
    }

    async fn open_write(&self, p: &str, offset: u64, truncate: bool) -> FsResult<Writer> {
        let np = path::normalize(p);
        {
            let g = self.nodes.read().unwrap();
            match path::parent(&np).and_then(|pp| g.get(&pp).cloned()) {
                Some(n) if n.is_dir => {}
                _ => {
                    return Err(FsError::new(
                        ErrKind::NotFound,
                        "Не удалось открыть файл для записи: папка не найдена",
                    ))
                }
            }
        }
        let prev = if truncate {
            vec![]
        } else {
            self.read_all(&np).unwrap_or_default()
        };
        let mut buf = prev;
        buf.truncate(offset as usize);
        Ok(Box::pin(MemWriter {
            path: np,
            buf,
            nodes: self.nodes.clone(),
            mode: 0o644,
        }))
    }

    async fn set_mtime(&self, p: &str, unix: i64) -> FsResult<()> {
        if let Some(n) = self.nodes.write().unwrap().get_mut(&path::normalize(p)) {
            n.modified = unix;
        }
        Ok(())
    }

    async fn chmod(&self, p: &str, mode: u32) -> FsResult<()> {
        match self.nodes.write().unwrap().get_mut(&path::normalize(p)) {
            Some(n) => {
                n.mode = mode & 0o7777;
                Ok(())
            }
            None => Err(FsError::new(ErrKind::NotFound, format!("«{p}» не найден"))),
        }
    }
}
