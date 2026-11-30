//! SFTP-сессия ядра: RawSftpSession поверх канала SSH (срез 3в).
//!
//! Высокоуровневый SftpSession russh-sftp приватит raw-сессию —
//! posix-rename из него недостижим, поэтому весь слой строится на
//! RawSftpSession (ревизия спеки). Метаданные-операции сериализуются
//! Mutex'ом (одна RPC за раз); отмены/прогресс (задача 2) Mutex не
//! берут. Слот SFTP — отдельный once-слот вне channel_limit, паритет
//! pty_slots.

use std::path::Path;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

use russh_sftp::client::rawsession::RawSftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use tokio_util::sync::CancellationToken;

/// Блок копирования: 32 КиБ (паритет сетевых чанков проекта).
const CHUNK: usize = 32 * 1024;
/// Вместимость очереди прогресса (финальное событие не вытесняется).
const PROGRESS_CAP: usize = 32;

/// Опции передачи (подмножество TransferOptions фасада, живущее в ядре).
#[derive(Debug, Clone, Default)]
pub struct TransferOptions {
    /// mtime локального файла выставить на remote (setstat после копирования)
    pub preserve_mtime: bool,
    /// Пропустить atomic (temp+rename) и писать напрямую
    pub direct: bool,
}

/// Событие прогресса: последний снапшот — истина; финальное
/// (done/cancelled) не вытесняется из очереди.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressEvent {
    pub transferred: u64,
    pub total: Option<u64>,
    pub done: bool,
    pub cancelled: bool,
}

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
    /// stat с проходом по симлинку (для «ссылка на каталог»).
    async fn stat_follow(&self, path: String) -> Result<FileAttributes, SftpError> {
        let _ = path;
        Err(SftpError::Protocol("stat_follow не поддерживается".into()))
    }
    /// Канонический путь (realpath) — домашний каталог SFTP-сессии.
    async fn canonicalize(&self, path: String) -> Result<String, SftpError> {
        let _ = path;
        Err(SftpError::Protocol("canonicalize не поддерживается".into()))
    }
}

/// Живой impl над RawSftpSession. Живой тест — sftp_live.rs;
/// конвертация ошибок через SftpError::from_raw.
pub struct RawOps {
    pub(crate) raw: RawSftpSession,
}

#[async_trait::async_trait]
impl SftpOps for RawOps {
    async fn lstat(&self, path: String) -> Result<FileAttributes, SftpError> {
        self.raw
            .lstat(path)
            .await
            .map(|a| a.attrs)
            .map_err(SftpError::from_raw)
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
            .mkdir(
                path,
                FileAttributes {
                    permissions: mode,
                    ..Default::default()
                },
            )
            .await
            .map(|_| ())
            .map_err(SftpError::from_raw)
    }

    async fn rmdir(&self, path: String) -> Result<(), SftpError> {
        self.raw
            .rmdir(path)
            .await
            .map(|_| ())
            .map_err(SftpError::from_raw)
    }

    async fn remove(&self, path: String) -> Result<(), SftpError> {
        self.raw
            .remove(path)
            .await
            .map(|_| ())
            .map_err(SftpError::from_raw)
    }

    async fn rename(&self, old: String, new: String) -> Result<(), SftpError> {
        self.raw
            .rename(old, new)
            .await
            .map(|_| ())
            .map_err(SftpError::from_raw)
    }

    async fn posix_rename(&self, old: String, new: String) -> Result<(), SftpError> {
        // posix-rename@openssh.com: аргументы — два SSH-string
        // (u32-длина + utf-8 байты), паритет wire-формата openssh.
        let mut data = Vec::with_capacity(old.len() + new.len() + 8);
        data.extend_from_slice(&(old.len() as u32).to_be_bytes());
        data.extend_from_slice(old.as_bytes());
        data.extend_from_slice(&(new.len() as u32).to_be_bytes());
        data.extend_from_slice(new.as_bytes());
        match self.raw.extended("posix-rename@openssh.com", data).await {
            Ok(_) => Ok(()),
            Err(err) => {
                let mapped = SftpError::from_raw(err);
                match mapped {
                    // расширение не поддержано сервером → фолбэк remove+rename
                    SftpError::Protocol(_) => {
                        self.raw.remove(&new).await.map_err(SftpError::from_raw)?;
                        self.raw
                            .rename(old, new)
                            .await
                            .map(|_| ())
                            .map_err(SftpError::from_raw)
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
        self.raw
            .close(handle)
            .await
            .map(|_| ())
            .map_err(SftpError::from_raw)
    }

    async fn read(&self, handle: String, offset: u64, len: u32) -> Result<Vec<u8>, SftpError> {
        use russh_sftp::client::error::Error as Raw;
        match self.raw.read(handle, offset, len).await {
            Ok(d) => Ok(d.data),
            // Read за концом файла: сервер отвечает Status(EOF) — это
            // штатный конец потока, а не ошибка.
            Err(Raw::Status(status)) if status.status_code == StatusCode::Eof => Ok(vec![]),
            Err(err) => Err(SftpError::from_raw(err)),
        }
    }

    async fn write(&self, handle: String, offset: u64, data: Vec<u8>) -> Result<(), SftpError> {
        self.raw
            .write(handle, offset, data)
            .await
            .map(|_| ())
            .map_err(SftpError::from_raw)
    }

    async fn opendir(&self, path: String) -> Result<String, SftpError> {
        self.raw
            .opendir(path)
            .await
            .map(|h| h.handle)
            .map_err(SftpError::from_raw)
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
        self.raw
            .close(handle)
            .await
            .map(|_| ())
            .map_err(SftpError::from_raw)
    }

    async fn stat_follow(&self, path: String) -> Result<FileAttributes, SftpError> {
        self.raw
            .stat(path)
            .await
            .map(|a| a.attrs)
            .map_err(SftpError::from_raw)
    }

    async fn canonicalize(&self, path: String) -> Result<String, SftpError> {
        self.raw
            .realpath(path)
            .await
            .map(|name| {
                name.files
                    .into_iter()
                    .next()
                    .map(|f| f.filename)
                    .unwrap_or_else(|| "/".into())
            })
            .map_err(SftpError::from_raw)
    }
}

/// Once-слот SFTP: один терминал-подобный канал на соединение,
/// вне channel_limit. Тестам не нужен токен — семантика как у
/// pty_slots (open/close_active/занят).
#[derive(Clone, Default)]
pub struct SftpSlots {
    inner: Arc<std::sync::atomic::AtomicBool>,
}

impl SftpSlots {
    pub fn open(&self) -> Result<(), SftpError> {
        use std::sync::atomic::Ordering::SeqCst;
        self.inner
            .compare_exchange(false, true, SeqCst, SeqCst)
            .map(|_| ())
            .map_err(|_| SftpError::AlreadyOpen)
    }

    pub fn close_active(&self, _reason: &str) {
        self.inner.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn is_open(&self) -> bool {
        self.inner.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Клон-ручка для on_close (закрытие из KernelSftp).
    pub(crate) fn clone_handle(&self) -> Self {
        self.clone()
    }
}

/// Метаданные-операции SFTP (транспорт — SftpOps). Передачи (задача 2)
/// не берут rpc-Mutex.
pub struct KernelSftp {
    ops: Arc<dyn SftpOps>,
    /// Сериализация RPC: одна операция за раз (паритет TransferQueue
    /// concurrency=1). cancel/progress НЕ берут этот Mutex.
    rpc: Mutex<()>,
    /// Прогресс передач: очередь с cap + гарантированный финал.
    progress: std::sync::Mutex<std::collections::VecDeque<ProgressEvent>>,
    /// Активная передача: cancel() — без rpc-Mutex.
    active_token: std::sync::Mutex<Option<CancellationToken>>,
    /// Освобождение слота/канала при close (ставит sftp_open в session).
    on_close: Box<dyn Fn() + Send + Sync>,
}

impl KernelSftp {
    pub fn new(ops: Arc<dyn SftpOps>) -> Self {
        Self {
            ops,
            rpc: Mutex::new(()),
            progress: std::sync::Mutex::new(std::collections::VecDeque::new()),
            active_token: std::sync::Mutex::new(None),
            on_close: Box::new(|| {}),
        }
    }

    /// Колбэк освобождения слота (вызывает sftp_open в session.rs).
    pub fn set_on_close(&mut self, f: Box<dyn Fn() + Send + Sync>) {
        self.on_close = f;
    }

    /// Закрыть сессию: освободить слот, дропнуть канал (stream).
    pub fn close(&self) {
        (self.on_close)();
    }

    // ---- прогресс и отмена (без rpc-Mutex) ----

    fn push_progress(&self, event: ProgressEvent) {
        let mut q = self.progress.lock().unwrap();
        if event.done || event.cancelled {
            q.clear(); // финал: предыдущие снапшоты не нужны
        } else {
            while q.len() >= PROGRESS_CAP {
                q.pop_front();
            }
        }
        q.push_back(event);
    }

    /// Вычитать накопленный прогресс (GUI-poll, без блокировок RPC).
    pub fn drain_progress(&self) -> Vec<ProgressEvent> {
        let mut q = self.progress.lock().unwrap();
        q.drain(..).collect()
    }

    /// Отменить активную передачу: token.cancel(), temp зачищает сама
    /// передача. Не блокируется передачей.
    pub fn cancel(&self) {
        if let Some(token) = self.active_token.lock().unwrap().as_ref() {
            token.cancel();
        }
    }

    fn register_token(&self, token: &CancellationToken) {
        *self.active_token.lock().unwrap() = Some(token.clone());
    }

    fn unregister_token(&self) {
        *self.active_token.lock().unwrap() = None;
    }

    fn temp_name(remote: &str) -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let hex = format!("{:x}", SEQ.fetch_add(1, Ordering::Relaxed));
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        format!("{remote}.remfiles-part-{hex}{nanos:x}")
    }

    pub async fn stat(&self, path: &str) -> Result<FileAttributes, SftpError> {
        let _guard = self.rpc.lock().await;
        self.ops.lstat(path.to_string()).await
    }

    /// stat с проходом по симлинку (атрибуты цели).
    pub async fn stat_follow(&self, path: &str) -> Result<FileAttributes, SftpError> {
        let _guard = self.rpc.lock().await;
        self.ops.stat_follow(path.to_string()).await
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
            .setstat(
                path.to_string(),
                FileAttributes {
                    permissions: Some(mode),
                    ..Default::default()
                },
            )
            .await
    }

    pub async fn chown(
        &self,
        path: &str,
        uid: Option<u32>,
        gid: Option<u32>,
    ) -> Result<(), SftpError> {
        let _guard = self.rpc.lock().await;
        self.ops
            .setstat(
                path.to_string(),
                FileAttributes {
                    uid,
                    gid,
                    ..Default::default()
                },
            )
            .await
    }

    /// Выставить время модификации (unix-секунды). Файловому менеджеру —
    /// сохранение mtime при копировании.
    pub async fn set_mtime(&self, path: &str, unix: i64) -> Result<(), SftpError> {
        let _guard = self.rpc.lock().await;
        let t = unix.clamp(0, u32::MAX as i64) as u32;
        self.ops
            .setstat(
                path.to_string(),
                FileAttributes {
                    atime: Some(t),
                    mtime: Some(t),
                    ..Default::default()
                },
            )
            .await
    }

    /// Канонический путь (realpath): домашний каталог SFTP-сессии.
    pub async fn canonicalize(&self, path: &str) -> Result<String, SftpError> {
        let _guard = self.rpc.lock().await;
        self.ops.canonicalize(path.to_string()).await
    }

    // ---- потоковые handle-операции (файловый менеджер) ----
    //
    // rpc-Mutex НЕ берётся: передача живёт долго, метаданные-RPC
    // блокировать нельзя (паритет upload/download).

    /// Открыть файл на чтение, вернуть handle. Куски — read_chunk.
    pub async fn open_read_handle(&self, path: &str) -> Result<String, SftpError> {
        self.ops
            .open(path.to_string(), OpenFlags::READ, FileAttributes::default())
            .await
    }

    /// Открыть файл на запись. `truncate` — обнулить; иначе запись с
    /// произвольного offset (докачка).
    pub async fn open_write_handle(&self, path: &str, truncate: bool) -> Result<String, SftpError> {
        let mut flags = OpenFlags::CREATE | OpenFlags::WRITE;
        if truncate {
            flags |= OpenFlags::TRUNCATE;
        }
        self.ops
            .open(path.to_string(), flags, FileAttributes::default())
            .await
    }

    /// Прочитать кусок файла: до `len` байт с offset; пустой Vec — EOF.
    pub async fn read_chunk(
        &self,
        handle: &str,
        offset: u64,
        len: u32,
    ) -> Result<Vec<u8>, SftpError> {
        self.ops.read(handle.to_string(), offset, len).await
    }

    /// Записать кусок файла по offset.
    pub async fn write_chunk(
        &self,
        handle: &str,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<(), SftpError> {
        self.ops.write(handle.to_string(), offset, data).await
    }

    /// Закрыть handle потоковой передачи.
    pub async fn close_handle(&self, handle: &str) -> Result<(), SftpError> {
        self.ops.close_handle(handle.to_string()).await
    }

    // ---- передачи (задача 2) ----

    /// Загрузка локального файла на remote. Атомарно: temp +
    /// posix-rename (фолбэк remove+rename). Отмена — token, temp
    /// зачищается. Прогресс — в очередь (drain_progress).
    pub async fn upload(
        &self,
        local: &Path,
        remote: &str,
        opts: TransferOptions,
        token: CancellationToken,
    ) -> Result<(), SftpError> {
        self.register_token(&token);
        let result = self.upload_inner(local, remote, &opts, &token).await;
        self.unregister_token();
        result
    }

    async fn upload_inner(
        &self,
        local: &Path,
        remote: &str,
        opts: &TransferOptions,
        token: &CancellationToken,
    ) -> Result<(), SftpError> {
        let mut file = tokio::fs::File::open(local).await.map_err(SftpError::Io)?;
        let total = file.metadata().await.map(|m| m.len()).ok();
        let temp = if opts.direct {
            remote.to_string()
        } else {
            Self::temp_name(remote)
        };

        // Цикл копирования: отмена/ошибка → зачистка temp.
        let write_result = async {
            let handle = self
                .ops
                .open(
                    temp.clone(),
                    OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE,
                    FileAttributes::default(),
                )
                .await?;
            let mut offset: u64 = 0;
            let mut buf = vec![0u8; CHUNK];
            let mut last_emit = std::time::Instant::now();
            loop {
                let n = tokio::select! {
                    _ = token.cancelled() => {
                        let _ = self.ops.close_handle(handle.clone()).await;
                        return Err(SftpError::Cancelled);
                    }
                    r = file.read(&mut buf) => r.map_err(SftpError::Io)?,
                };
                if n == 0 {
                    break;
                }
                self.ops
                    .write(handle.clone(), offset, buf[..n].to_vec())
                    .await?;
                offset += n as u64;
                if last_emit.elapsed() >= std::time::Duration::from_millis(50) {
                    self.push_progress(ProgressEvent {
                        transferred: offset,
                        total,
                        done: false,
                        cancelled: false,
                    });
                    last_emit = std::time::Instant::now();
                }
            }
            self.ops.close_handle(handle).await?;
            Ok(offset)
        }
        .await;

        let written = match write_result {
            Ok(w) => w,
            Err(err) => {
                if !opts.direct {
                    let _ = self.ops.remove(temp.clone()).await;
                }
                self.push_progress(ProgressEvent {
                    transferred: 0,
                    total,
                    done: false,
                    cancelled: matches!(err, SftpError::Cancelled),
                });
                return Err(err);
            }
        };

        // Права/время — до rename (setstat по temp).
        if opts.preserve_mtime {
            if let Ok(meta) = std::fs::metadata(local) {
                if let Ok(mtime) = meta.modified() {
                    if let Ok(secs) = mtime.duration_since(std::time::UNIX_EPOCH) {
                        let _ = self
                            .ops
                            .setstat(
                                temp.clone(),
                                FileAttributes {
                                    mtime: Some(secs.as_secs() as u32),
                                    ..Default::default()
                                },
                            )
                            .await;
                    }
                }
            }
        }

        if opts.direct {
            self.push_progress(ProgressEvent {
                transferred: written,
                total,
                done: true,
                cancelled: false,
            });
            return Ok(());
        }

        // atomic: posix-rename, при отказе расширения — remove+rename.
        let rename_result = self
            .ops
            .posix_rename(temp.clone(), remote.to_string())
            .await;
        let rename_result = match rename_result {
            Ok(()) => Ok(()),
            Err(SftpError::Protocol(_)) => {
                self.ops.remove(remote.to_string()).await?;
                self.ops.rename(temp.clone(), remote.to_string()).await
            }
            Err(other) => Err(other),
        };

        match rename_result {
            Ok(()) => {
                self.push_progress(ProgressEvent {
                    transferred: written,
                    total,
                    done: true,
                    cancelled: false,
                });
                Ok(())
            }
            Err(err) => {
                let _ = self.ops.remove(temp).await;
                self.push_progress(ProgressEvent {
                    transferred: 0,
                    total,
                    done: false,
                    cancelled: false,
                });
                Err(err)
            }
        }
    }

    /// Скачивание remote в локальный файл (без atomic — читаем готовое).
    pub async fn download(
        &self,
        remote: &str,
        local: &Path,
        token: CancellationToken,
    ) -> Result<(), SftpError> {
        self.register_token(&token);
        let result = self.download_inner(remote, local, &token).await;
        self.unregister_token();
        result
    }

    async fn download_inner(
        &self,
        remote: &str,
        local: &Path,
        token: &CancellationToken,
    ) -> Result<(), SftpError> {
        let meta = self.ops.lstat(remote.to_string()).await?;
        let total = meta.size;
        let mut out = tokio::fs::File::create(local)
            .await
            .map_err(SftpError::Io)?;
        let handle = self
            .ops
            .open(
                remote.to_string(),
                OpenFlags::READ,
                FileAttributes::default(),
            )
            .await?;

        let read_handle = handle.clone();
        let copy_result: Result<u64, SftpError> = async {
            let mut offset: u64 = 0;
            let mut last_emit = std::time::Instant::now();
            loop {
                let data = tokio::select! {
                    _ = token.cancelled() => return Err(SftpError::Cancelled),
                    r = self.ops.read(read_handle.clone(), offset, CHUNK as u32) => r?,
                };
                if data.is_empty() {
                    break;
                }
                out.write_all(&data).await.map_err(SftpError::Io)?;
                offset += data.len() as u64;
                if last_emit.elapsed() >= std::time::Duration::from_millis(50) {
                    self.push_progress(ProgressEvent {
                        transferred: offset,
                        total,
                        done: false,
                        cancelled: false,
                    });
                    last_emit = std::time::Instant::now();
                }
            }
            Ok(offset)
        }
        .await;
        let close_result = self.ops.close_handle(handle).await;
        let copy_result = match copy_result {
            Ok(written) => close_result.map(|()| written),
            Err(err) => Err(err),
        };

        let written = match copy_result {
            Ok(w) => w,
            Err(err) => {
                // недокачанный локальный файл не оставляем
                let _ = tokio::fs::remove_file(local).await;
                self.push_progress(ProgressEvent {
                    transferred: 0,
                    total,
                    done: false,
                    cancelled: matches!(err, SftpError::Cancelled),
                });
                return Err(err);
            }
        };
        out.flush().await.map_err(SftpError::Io)?;
        self.push_progress(ProgressEvent {
            transferred: written,
            total,
            done: true,
            cancelled: false,
        });
        Ok(())
    }

    /// Чтение файла целиком с лимитом (редактор): паритет
    /// sftp_backend.read_file — читаем max_bytes+1, превышение → ошибка.
    pub async fn read_file(&self, remote: &str, max_bytes: u64) -> Result<Vec<u8>, SftpError> {
        let _guard = self.rpc.lock().await;
        let handle = self
            .ops
            .open(
                remote.to_string(),
                OpenFlags::READ,
                FileAttributes::default(),
            )
            .await?;
        let mut out = Vec::new();
        let mut offset: u64 = 0;
        loop {
            let want = (max_bytes + 1 - out.len() as u64).min(CHUNK as u64) as u32;
            let data = self.ops.read(handle.clone(), offset, want).await?;
            if data.is_empty() {
                break;
            }
            out.extend_from_slice(&data);
            if out.len() as u64 > max_bytes {
                let _ = self.ops.close_handle(handle).await;
                return Err(SftpError::Protocol(format!("файл больше {max_bytes} байт")));
            }
            offset += data.len() as u64;
        }
        self.ops.close_handle(handle).await?;
        Ok(out)
    }

    /// Атомарная запись: temp + posix-rename (режим — на temp).
    pub async fn write_file_atomic(
        &self,
        remote: &str,
        data: Vec<u8>,
        mode: Option<u32>,
    ) -> Result<(), SftpError> {
        let _guard = self.rpc.lock().await;
        let temp = Self::temp_name(remote);
        let handle = self
            .ops
            .open(
                temp.clone(),
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE,
                FileAttributes::default(),
            )
            .await?;
        let write_result = self.ops.write(handle.clone(), 0, data).await;
        let close_result = self.ops.close_handle(handle).await;
        if let Err(err) = write_result {
            let _ = self.ops.remove(temp).await;
            return Err(err);
        }
        close_result?;
        if let Some(mode) = mode {
            let _ = self
                .ops
                .setstat(
                    temp.clone(),
                    FileAttributes {
                        permissions: Some(mode),
                        ..Default::default()
                    },
                )
                .await;
        }
        match self
            .ops
            .posix_rename(temp.clone(), remote.to_string())
            .await
        {
            Ok(()) => Ok(()),
            Err(SftpError::Protocol(_)) => {
                self.ops.remove(remote.to_string()).await?;
                self.ops.rename(temp, remote.to_string()).await
            }
            Err(err) => {
                let _ = self.ops.remove(temp).await;
                Err(err)
            }
        }
    }
}
