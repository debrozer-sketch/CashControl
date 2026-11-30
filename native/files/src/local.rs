//! Локальная файловая система (tokio::fs). Внутренние пути — с `/`.

use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use crate::path;
use crate::vfs::*;

#[derive(Default)]
pub struct LocalFs;

fn native(p: &str) -> PathBuf {
    if cfg!(windows) {
        let n = path::normalize(p);
        PathBuf::from(n.replace('/', "\\"))
    } else {
        PathBuf::from(path::normalize(p))
    }
}

fn map_err(e: std::io::Error, what: &str, p: &str) -> FsError {
    use std::io::ErrorKind::*;
    let kind = match e.kind() {
        NotFound => ErrKind::NotFound,
        PermissionDenied => ErrKind::Permission,
        AlreadyExists => ErrKind::Exists,
        _ => ErrKind::Other,
    };
    let msg = match kind {
        ErrKind::NotFound => format!("{what}: «{p}» не найден"),
        ErrKind::Permission => format!("{what}: нет доступа к «{p}»"),
        ErrKind::Exists => format!("{what}: «{p}» уже существует"),
        _ => {
            // каталог не пуст и др. приходят как Other/DirectoryNotEmpty
            if e.raw_os_error().is_some_and(|c| c == 39 || c == 145) {
                return FsError::new(ErrKind::NotEmpty, format!("{what}: каталог «{p}» не пуст"));
            }
            format!("{what}: «{p}»: {e}")
        }
    };
    FsError::new(kind, msg)
}

fn to_entry(
    name: String,
    meta: &std::fs::Metadata,
    link_meta: Option<&std::fs::Metadata>,
) -> Entry {
    let secs = |m: &std::fs::Metadata| {
        m.modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    };
    let is_link = link_meta.is_some_and(|l| l.file_type().is_symlink());
    let kind = if is_link {
        EntryKind::Symlink
    } else if meta.is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::File
    };
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::MetadataExt;
        Some(meta.mode() & 0o7777)
    };
    #[cfg(not(unix))]
    let mode = None;
    Entry {
        name,
        kind,
        size: if meta.is_dir() { 0 } else { meta.len() },
        modified: secs(meta),
        mode,
        owner: None,
        link_to_dir: is_link && meta.is_dir(),
    }
}

#[cfg(windows)]
fn drives() -> Vec<String> {
    ('A'..='Z')
        .map(|c| format!("{c}:/"))
        .filter(|d| std::path::Path::new(&d.replace('/', "\\")).exists())
        .collect()
}

#[async_trait::async_trait]
impl FsSource for LocalFs {
    fn kind(&self) -> SourceKind {
        SourceKind::Local
    }
    fn id(&self) -> String {
        "local".into()
    }
    fn label(&self) -> String {
        "Этот ПК".into()
    }

    async fn home(&self) -> FsResult<String> {
        let h = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_else(|_| "/".into());
        Ok(path::normalize(&h))
    }

    async fn roots(&self) -> Vec<String> {
        #[cfg(windows)]
        {
            return drives();
        }
        #[cfg(not(windows))]
        {
            vec![]
        }
    }

    async fn list(&self, p: &str) -> FsResult<Vec<Entry>> {
        #[cfg(windows)]
        if path::normalize(p) == "/" {
            return Ok(drives()
                .into_iter()
                .map(|d| Entry::dir(d.trim_end_matches('/'), 0))
                .collect());
        }
        let np = native(p);
        let mut rd = tokio::fs::read_dir(&np)
            .await
            .map_err(|e| map_err(e, "Не удалось открыть папку", p))?;
        let mut out = vec![];
        while let Some(it) = rd
            .next_entry()
            .await
            .map_err(|e| map_err(e, "Ошибка чтения папки", p))?
        {
            let name = it.file_name().to_string_lossy().to_string();
            let lmeta = tokio::fs::symlink_metadata(it.path()).await;
            match lmeta {
                Ok(lm) if lm.file_type().is_symlink() => match tokio::fs::metadata(it.path()).await
                {
                    Ok(m) => out.push(to_entry(name, &m, Some(&lm))),
                    // битая ссылка: показываем как ссылку без цели
                    Err(_) => out.push(Entry {
                        name,
                        kind: EntryKind::Symlink,
                        size: 0,
                        modified: 0,
                        mode: None,
                        owner: None,
                        link_to_dir: false,
                    }),
                },
                Ok(lm) => out.push(to_entry(name, &lm, None)),
                // файл исчез между readdir и stat — пропускаем, листинг не роняем
                Err(_) => {}
            }
        }
        Ok(out)
    }

    async fn stat(&self, p: &str) -> FsResult<Entry> {
        let np = native(p);
        let lm = tokio::fs::symlink_metadata(&np)
            .await
            .map_err(|e| map_err(e, "Не удалось получить сведения", p))?;
        let name = path::file_name(p).unwrap_or_else(|| p.to_string());
        if lm.file_type().is_symlink() {
            return match tokio::fs::metadata(&np).await {
                Ok(m) => Ok(to_entry(name, &m, Some(&lm))),
                Err(_) => Ok(Entry {
                    name,
                    kind: EntryKind::Symlink,
                    size: 0,
                    modified: 0,
                    mode: None,
                    owner: None,
                    link_to_dir: false,
                }),
            };
        }
        Ok(to_entry(name, &lm, None))
    }

    async fn mkdir(&self, p: &str) -> FsResult<()> {
        tokio::fs::create_dir(native(p))
            .await
            .map_err(|e| map_err(e, "Не удалось создать папку", p))
    }

    async fn remove_file(&self, p: &str) -> FsResult<()> {
        tokio::fs::remove_file(native(p))
            .await
            .map_err(|e| map_err(e, "Не удалось удалить файл", p))
    }

    async fn remove_dir(&self, p: &str) -> FsResult<()> {
        tokio::fs::remove_dir(native(p))
            .await
            .map_err(|e| map_err(e, "Не удалось удалить папку", p))
    }

    async fn rename(&self, from: &str, to: &str) -> FsResult<()> {
        // rename молча перезаписывает файл назначения — вызывающий обязан проверить заранее
        tokio::fs::rename(native(from), native(to))
            .await
            .map_err(|e| map_err(e, "Не удалось переименовать", from))
    }

    async fn open_read(&self, p: &str, offset: u64) -> FsResult<Reader> {
        use tokio::io::AsyncSeekExt;
        let mut f = tokio::fs::File::open(native(p))
            .await
            .map_err(|e| map_err(e, "Не удалось открыть файл", p))?;
        if offset > 0 {
            f.seek(std::io::SeekFrom::Start(offset))
                .await
                .map_err(|e| map_err(e, "Не удалось перемотать файл", p))?;
        }
        Ok(Box::pin(f))
    }

    async fn open_write(&self, p: &str, offset: u64, truncate: bool) -> FsResult<Writer> {
        use tokio::io::AsyncSeekExt;
        let np = native(p);
        let mut f = if truncate {
            tokio::fs::File::create(&np).await
        } else {
            tokio::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&np)
                .await
        }
        .map_err(|e| map_err(e, "Не удалось открыть файл для записи", p))?;
        if !truncate && offset > 0 {
            f.seek(std::io::SeekFrom::Start(offset))
                .await
                .map_err(|e| map_err(e, "Не удалось перемотать файл", p))?;
        }
        Ok(Box::pin(f))
    }

    async fn set_mtime(&self, p: &str, unix: i64) -> FsResult<()> {
        let np = native(p);
        let t = UNIX_EPOCH + Duration::from_secs(unix.max(0) as u64);
        tokio::task::spawn_blocking(move || {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&np)
                .and_then(|f| f.set_modified(t))
        })
        .await
        .map_err(|e| FsError::other(e.to_string()))?
        .map_err(|e| map_err(e, "Не удалось выставить время", p))
    }

    async fn chmod(&self, p: &str, mode: u32) -> FsResult<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            return tokio::fs::set_permissions(native(p), std::fs::Permissions::from_mode(mode))
                .await
                .map_err(|e| map_err(e, "Не удалось изменить права", p));
        }
        #[cfg(not(unix))]
        {
            let _ = (p, mode);
            Err(FsError::other("Права доступа Unix недоступны в Windows"))
        }
    }
}
