//! SFTP-сессия ядра: RawSftpSession поверх канала SSH (срез 3в).
//!
//! Высокоуровневый SftpSession russh-sftp приватит raw-сессию —
//! posix-rename из него недостижим, поэтому весь слой строится на
//! RawSftpSession (ревизия спеки). Метаданные-операции сериализуются
//! Mutex'ом (одна RPC за раз); отмены/прогресс (задача 2) Mutex не
//! берут. Слот SFTP — отдельный once-слот вне channel_limit, паритет
//! pty_slots.

use std::sync::Arc;

use tokio::sync::Mutex;

use russh_sftp::client::rawsession::RawSftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};

/// Ошибки SFTP-слоя: теги — часть контракта моста.
#[derive(Debug, thiserror::Error)]
pub enum SftpError {
    #[error("not_connected")]
    NotConnected,
    #[error("already_open")]
    AlreadyOpen,
    #[error("no_subsystem")]
    NoSubsystem,
    #[error("timeout")]
    Timeout,
    #[error("cancelled")]
    Cancelled,
    #[error("not_found")]
    NotFound,
    #[error("permission_denied")]
    PermissionDenied,
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

impl SftpError {
    /// Маппинг errno/статусов russh-sftp в теги.
    pub fn from_raw(err: russh_sftp::client::error::Error) -> Self {
        use russh_sftp::client::error::Error as Raw;
        match err {
            Raw::Status(status) => match status.status_code {
                StatusCode::NoSuchFile => SftpError::NotFound,
                StatusCode::PermissionDenied => SftpError::PermissionDenied,
                StatusCode::Eof => SftpError::Protocol("eof".into()),
                code => SftpError::Protocol(format!("{code}: {}", status.error_message)),
            },
            Raw::Timeout => SftpError::Timeout,
            other => SftpError::Protocol(other.to_string()),
        }
    }
}

/// Запись каталога: то, что нужно GUI/сервису (паритет parse_ls_la_line).
#[derive(Debug, Clone)]
pub struct SftpEntry {
    pub name: String,
    pub size: Option<u64>,
    pub mtime: Option<u32>,
    pub permissions: Option<u32>,
    pub is_dir: bool,
    pub is_symlink: bool,
}

fn entry_of(name: String, attrs: FileAttributes) -> SftpEntry {
    SftpEntry {
        name,
        size: attrs.size,
        mtime: attrs.mtime,
        permissions: attrs.permissions,
        is_dir: attrs.is_dir(),
        is_symlink: attrs.is_symlink(),
    }
}

/// Абстракция raw-операций: живой impl — RawSftpSession, тесты — моки.
#[async_trait::async_trait]
pub trait SftpOps: Send + Sync {
    async fn lstat(&self, path: String) -> Result<FileAttributes, SftpError>;
    async fn setstat(&self, path: String, attrs: FileAttributes) -> Result<(), SftpError>;
    async fn mkdir(&self, path: String, mode: Option<u32>) -> Result<(), SftpError>;
    async fn rmdir(&self, path: String) -> Result<(), SftpError>;
    async fn remove(&self, path: String) -> Result<(), SftpError>;
    async fn rename(&self, old: String, new: String) -> Result<(), SftpError>;
    /// posix-rename@openssh.com — только для temp→target (atomic).
    async fn posix_rename(&self, old: String, new: String) -> Result<(), SftpError>;
    async fn open(
        &self,
        path: String,
        flags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<String, SftpError>;
    async fn close_handle(&self, handle: String) -> Result<(), SftpError>;
    async fn read(&self, handle: String, offset: u64, len: u32) -> Result<Vec<u8>, SftpError>;
    async fn write(&self, handle: String, offset: u64, data: Vec<u8>) -> Result<(), SftpError>;
    async fn opendir(&self, path: String) -> Result<String, SftpError>;
    async fn readdir(&self, handle: String) -> Result<Vec<(String, FileAttributes)>, SftpError>;
    async fn close_dir(&self, handle: String) -> Result<(), SftpError>;
}

/// Живой impl над RawSftpSession. Живой тест — sftp_live.rs;
/// конвертация ошибок через SftpError::from_raw.
pub struct RawOps {
    pub(crate) raw: RawSftpSession,
}

#[async_trait::async_trait]
impl SftpOps for RawOps {
    async fn lstat(&self, path: String) -> Result<FileAttributes, SftpError> {
        self.raw.lstat(path).await.map(|a| a.attrs).map_err(SftpError::from_raw)
    }

    async fn setstat(&self, path: String, attrs: FileAttributes) -> Result<(), SftpError> {
        self.raw
            .setstat(path, attrs)
            .await
            .map(|_| ())
            .map_err(SftpError::from_raw)
    }

    async fn mkdir(&self, path: String, mode: Option<u32>) -> Result<(), SftpError> {
        self.raw
            .mkdir(path, FileAttributes { permissions: mode, ..Default::default() })
            .await
            .map(|_| ())
            .map_err(SftpError::from_raw)
    }

    async fn rmdir(&self, path: String) -> Result<(), SftpError> {
        self.raw.rmdir(path).await.map(|_| ()).map_err(SftpError::from_raw)
    }

    async fn remove(&self, path: String) -> Result<(), SftpError> {
        self.raw.remove(path).await.map(|_| ()).map_err(SftpError::from_raw)
    }

    async fn rename(&self, old: String, new: String) -> Result<(), SftpError> {
        self.raw.rename(old, new).await.map(|_| ()).map_err(SftpError::from_raw)
    }

    async fn posix_rename(&self, old: String, new: String) -> Result<(), SftpError> {
        // posix-rename@openssh.com: аргументы — две NULL-терминированные
        // строки (utf-8), паритет wire-формата расширения openssh.
        let mut data = Vec::with_capacity(old.len() + new.len() + 2);
        data.extend_from_slice(old.as_bytes());
        data.push(0);
        data.extend_from_slice(new.as_bytes());
        data.push(0);
        match self.raw.extended("posix-rename@openssh.com", data).await {
            Ok(_) => Ok(()),
            Err(err) => {
                let mapped = SftpError::from_raw(err);
                match mapped {
                    // расширение не поддержано сервером → фолбэк remove+rename
                    SftpError::Protocol(_) => {
                        self.raw.remove(&new).await.map_err(SftpError::from_raw)?;
                        self.raw.rename(old, new).await.map(|_| ()).map_err(SftpError::from_raw)
                    }
                    other => Err(other),
                }
            }
        }
    }

    async fn open(
        &self,
        path: String,
        flags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<String, SftpError> {
        self.raw
            .open(path, flags, attrs)
            .await
            .map(|h| h.handle)
            .map_err(SftpError::from_raw)
    }

    async fn close_handle(&self, handle: String) -> Result<(), SftpError> {
        self.raw.close(handle).await.map(|_| ()).map_err(SftpError::from_raw)
    }

    async fn read(&self, handle: String, offset: u64, len: u32) -> Result<Vec<u8>, SftpError> {
        self.raw
            .read(handle, offset, len)
            .await
            .map(|d| d.data)
            .map_err(SftpError::from_raw)
    }

    async fn write(&self, handle: String, offset: u64, data: Vec<u8>) -> Result<(), SftpError> {
        self.raw
            .write(handle, offset, data)
            .await
            .map(|_| ())
            .map_err(SftpError::from_raw)
    }

    async fn opendir(&self, path: String) -> Result<String, SftpError> {
        self.raw.opendir(path).await.map(|h| h.handle).map_err(SftpError::from_raw)
    }

    async fn readdir(&self, handle: String) -> Result<Vec<(String, FileAttributes)>, SftpError> {
        self.raw
            .readdir(handle)
            .await
            .map(|name| {
                name.files
                    .into_iter()
                    .map(|f| (f.filename, f.attrs))
                    .collect()
            })
            .map_err(SftpError::from_raw)
    }

    async fn close_dir(&self, handle: String) -> Result<(), SftpError> {
        self.raw.close(handle).await.map(|_| ()).map_err(SftpError::from_raw)
    }
}

/// Once-слот SFTP: один терминал-подобный канал на соединение,
/// вне channel_limit. Тестам не нужен токен — семантика как у
/// pty_slots (open/close_active/занят).
#[derive(Default)]
pub struct SftpSlots {
    open: std::sync::atomic::AtomicBool,
}

impl SftpSlots {
    pub fn open(&self) -> Result<(), SftpError> {
        use std::sync::atomic::Ordering::SeqCst;
        self.open
            .compare_exchange(false, true, SeqCst, SeqCst)
            .map(|_| ())
            .map_err(|_| SftpError::AlreadyOpen)
    }

    pub fn close_active(&self, _reason: &str) {
        self.open.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn is_open(&self) -> bool {
        self.open.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Метаданные-операции SFTP (транспорт — SftpOps). Передачи — задача 2.
pub struct KernelSftp {
    ops: Arc<dyn SftpOps>,
    /// Сериализация RPC: одна операция за раз (паритет TransferQueue
    /// concurrency=1). cancel/progress в задачу 2 НЕ берут этот Mutex.
    rpc: Mutex<()>,
}

impl KernelSftp {
    pub fn new(ops: Arc<dyn SftpOps>) -> Self {
        Self { ops, rpc: Mutex::new(()) }
    }

    pub async fn stat(&self, path: &str) -> Result<FileAttributes, SftpError> {
        let _guard = self.rpc.lock().await;
        self.ops.lstat(path.to_string()).await
    }

    pub async fn list_dir(&self, path: &str) -> Result<Vec<SftpEntry>, SftpError> {
        let _guard = self.rpc.lock().await;
        let handle = self.ops.opendir(path.to_string()).await?;
        let mut entries = Vec::new();
        loop {
            match self.ops.readdir(handle.clone()).await {
                Ok(page) => entries.extend(page.into_iter().map(|(n, a)| entry_of(n, a))),
                Err(SftpError::Protocol(text)) if text == "eof" => break,
                Err(err) => {
                    let _ = self.ops.close_dir(handle).await;
                    return Err(err);
                }
            }
        }
        self.ops.close_dir(handle).await?;
        Ok(entries)
    }

    pub async fn mkdir(&self, path: &str, mode: Option<u32>) -> Result<(), SftpError> {
        let _guard = self.rpc.lock().await;
        self.ops.mkdir(path.to_string(), mode).await
    }

    pub async fn rmdir(&self, path: &str) -> Result<(), SftpError> {
        let _guard = self.rpc.lock().await;
        self.ops.rmdir(path.to_string()).await
    }

    pub async fn rename(&self, old: &str, new: &str) -> Result<(), SftpError> {
        let _guard = self.rpc.lock().await;
        // Паритет sftp_backend.rename: голый rename БЕЗ перезаписи.
        self.ops.rename(old.to_string(), new.to_string()).await
    }

    pub async fn remove(&self, path: &str) -> Result<(), SftpError> {
        let _guard = self.rpc.lock().await;
        self.ops.remove(path.to_string()).await
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> Result<(), SftpError> {
        let _guard = self.rpc.lock().await;
        self.ops
            .setstat(path.to_string(), FileAttributes { permissions: Some(mode), ..Default::default() })
            .await
    }

    pub async fn chown(&self, path: &str, uid: Option<u32>, gid: Option<u32>) -> Result<(), SftpError> {
        let _guard = self.rpc.lock().await;
        self.ops
            .setstat(
                path.to_string(),
                FileAttributes { uid, gid, ..Default::default() },
            )
            .await
    }

    /// Доступ к ops для задач 2 (передачи) — task'и не берут rpc-Mutex.
    #[allow(dead_code)] // используется задачей 2 (передачи)
    pub(crate) fn ops(&self) -> &Arc<dyn SftpOps> {
        &self.ops
    }
}
