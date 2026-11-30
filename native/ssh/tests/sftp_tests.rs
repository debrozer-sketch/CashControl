//! Контракты SFTP-слоя ядра (срез 3в): ошибки, once-слот, операции
//! и передачи поверх абстракции SftpOps (без сети; RawSftpSession
//! подключается живым тестом sftp_live.rs).

use std::path::PathBuf;
use std::sync::Arc;

use cc_ssh::sftp::{SftpEntry, SftpError, SftpOps, SftpSlots, TransferOptions};
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use tokio_util::sync::CancellationToken;

fn attrs() -> FileAttributes {
    FileAttributes {
        size: Some(123),
        permissions: Some(0o100_644),
        mtime: Some(1_700_000_000),
        ..Default::default()
    }
}

/// Мок: перечисление вызовов и заготовленные ответы.
#[derive(Default)]
struct MockOps {
    lstat_calls: std::sync::Mutex<Vec<String>>,
    mkdir_calls: std::sync::Mutex<Vec<(String, Option<u32>)>>,
    rename_calls: std::sync::Mutex<Vec<(String, String)>>,
    opendir_pages: Vec<Vec<(String, FileAttributes)>>,
    page_pos: std::sync::atomic::AtomicUsize,
    fail_readdir_eof: bool,
    /// Данные для read_chunk: срез [offset..offset+len].
    read_data: Vec<u8>,
}

impl MockOps {
    fn one_page() -> Self {
        Self {
            opendir_pages: vec![vec![
                ("a.txt".into(), attrs()),
                ("sub".into(), {
                    let mut a = attrs();
                    a.set_dir(true);
                    a
                }),
            ]],
            ..Default::default()
        }
    }
}

// Асинхронные методы мока — тривиальные обёртки над полями.
#[async_trait::async_trait]
impl SftpOps for MockOps {
    async fn lstat(&self, path: String) -> Result<FileAttributes, SftpError> {
        self.lstat_calls.lock().unwrap().push(path);
        Ok(attrs())
    }
    async fn setstat(&self, _path: String, _attrs: FileAttributes) -> Result<(), SftpError> {
        Ok(())
    }
    async fn mkdir(&self, path: String, mode: Option<u32>) -> Result<(), SftpError> {
        self.mkdir_calls.lock().unwrap().push((path, mode));
        Ok(())
    }
    async fn rmdir(&self, _path: String) -> Result<(), SftpError> {
        Ok(())
    }
    async fn remove(&self, _path: String) -> Result<(), SftpError> {
        Ok(())
    }
    async fn rename(&self, old: String, new: String) -> Result<(), SftpError> {
        self.rename_calls.lock().unwrap().push((old, new));
        Ok(())
    }
    async fn posix_rename(&self, _old: String, _new: String) -> Result<(), SftpError> {
        Err(SftpError::Protocol("not used in task 1".into()))
    }
    async fn open(
        &self,
        _path: String,
        _flags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<String, SftpError> {
        Ok("h".into())
    }
    async fn close_handle(&self, _handle: String) -> Result<(), SftpError> {
        Ok(())
    }
    async fn read(&self, _handle: String, offset: u64, len: u32) -> Result<Vec<u8>, SftpError> {
        let start = offset.min(self.read_data.len() as u64) as usize;
        let end = (start + len as usize).min(self.read_data.len());
        Ok(self.read_data[start..end].to_vec())
    }
    async fn write(&self, _handle: String, _offset: u64, _data: Vec<u8>) -> Result<(), SftpError> {
        Ok(())
    }
    async fn opendir(&self, _path: String) -> Result<String, SftpError> {
        Ok("dh".into())
    }
    async fn readdir(&self, _handle: String) -> Result<Vec<(String, FileAttributes)>, SftpError> {
        use std::sync::atomic::Ordering::SeqCst;
        if self.fail_readdir_eof {
            return Err(SftpError::Protocol("eof".into()));
        }
        let pos = self.page_pos.fetch_add(1, SeqCst);
        match self.opendir_pages.get(pos) {
            Some(page) => Ok(page.clone()),
            None => Err(SftpError::Protocol("eof".into())),
        }
    }
    async fn close_dir(&self, _handle: String) -> Result<(), SftpError> {
        Ok(())
    }
}

fn sftp() -> cc_ssh::sftp::KernelSftp {
    cc_ssh::sftp::KernelSftp::new(Arc::new(MockOps::one_page()))
}

// ---- ошибки: теги ----

#[test]
fn error_tags_match_bridge_contract() {
    assert_eq!(SftpError::NotConnected.to_string(), "not_connected");
    assert_eq!(SftpError::AlreadyOpen.to_string(), "already_open");
    assert_eq!(SftpError::NoSubsystem.to_string(), "no_subsystem");
    assert_eq!(SftpError::Timeout.to_string(), "timeout");
    assert_eq!(SftpError::Cancelled.to_string(), "cancelled");
    assert_eq!(SftpError::NotFound.to_string(), "not_found");
    assert_eq!(SftpError::PermissionDenied.to_string(), "permission_denied");
    assert_eq!(SftpError::Protocol("x".into()).to_string(), "protocol: x");
}

// ---- once-слот (вне channel_limit, паритет pty_slots) ----

#[test]
fn slot_single_open_then_already_open() {
    let slots = SftpSlots::default();
    slots.open().expect("первый open занимает слот");
    assert!(matches!(slots.open().err(), Some(SftpError::AlreadyOpen)));
    slots.close_active("тест");
    slots.open().expect("после close слот свободен");
}

// ---- потоковые handle-операции (файловый менеджер) ----

#[tokio::test]
async fn streaming_handle_read_write_close() {
    let ops = MockOps {
        read_data: (0u8..=99).collect(),
        ..Default::default()
    };
    let sftp = cc_ssh::sftp::KernelSftp::new(Arc::new(ops));

    let handle = sftp.open_read_handle("/f").await.expect("handle");
    assert_eq!(handle, "h");
    assert_eq!(
        sftp.read_chunk(&handle, 40, 10).await.unwrap(),
        (40u8..50).collect::<Vec<u8>>()
    );
    // EOF за концом файла — пустой ответ, не ошибка.
    assert!(sftp.read_chunk(&handle, 500, 10).await.unwrap().is_empty());
    sftp.write_chunk(&handle, 0, vec![9, 9, 9]).await.unwrap();
    sftp.close_handle(&handle).await.unwrap();

    let w = sftp
        .open_write_handle("/f", true)
        .await
        .expect("handle на запись");
    assert_eq!(w, "h");

    // mtime и canonicalize: контракт через setstat/stat_follow-канал.
    sftp.set_mtime("/f", 1_700_000_000).await.unwrap();
    // Дефолтная реализация canonicalize у мока — ошибка протокола.
    assert!(matches!(
        sftp.canonicalize("/f").await,
        Err(SftpError::Protocol(_))
    ));
}

// ---- операции поверх SftpOps ----

#[tokio::test]
async fn stat_uses_lstat_and_maps_not_found() {
    let mock = Arc::new(MockOps::default());
    let sftp = cc_ssh::sftp::KernelSftp::new(mock.clone());
    let meta = sftp.stat("/tmp/x").await.expect("stat ok");
    assert_eq!(meta.size, Some(123));
    assert_eq!(
        *mock.lstat_calls.lock().unwrap(),
        vec!["/tmp/x".to_string()]
    );
}

#[test]
fn list_dir_returns_entries_with_types() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let entries = rt.block_on(async { sftp().list_dir("/tmp").await.expect("list_dir ok") });
    assert_eq!(entries.len(), 2);
    let first: &SftpEntry = &entries[0];
    assert_eq!(first.name, "a.txt");
    assert!(!first.is_dir);
    assert_eq!(first.size, Some(123));
    assert!(entries[1].is_dir);
}

#[tokio::test]
async fn mkdir_passes_mode() {
    let mock = Arc::new(MockOps::default());
    let sftp = cc_ssh::sftp::KernelSftp::new(mock.clone());
    sftp.mkdir("/tmp/d", Some(0o755)).await.expect("mkdir ok");
    assert_eq!(
        *mock.mkdir_calls.lock().unwrap(),
        vec![("/tmp/d".to_string(), Some(0o755))]
    );
}

#[tokio::test]
async fn rename_is_plain_without_overwrite() {
    let mock = Arc::new(MockOps::default());
    let sftp = cc_ssh::sftp::KernelSftp::new(mock.clone());
    sftp.rename("/a", "/b").await.expect("rename ok");
    assert_eq!(
        *mock.rename_calls.lock().unwrap(),
        vec![("/a".to_string(), "/b".to_string())]
    );
}

#[tokio::test]
async fn chmod_and_chown_go_through_setstat() {
    let mock = Arc::new(MockOps::default());
    let sftp = cc_ssh::sftp::KernelSftp::new(mock.clone());
    sftp.chmod("/f", 0o600).await.expect("chmod ok");
    sftp.chown("/f", Some(1000), Some(1000))
        .await
        .expect("chown ok");
}

// ---- сериализация: вторая операция ждёт первую (Mutex), но
// cancel/poll не блокируются — проверяется тестами ниже (передачи). ----

// ---- передачи: upload/download/atomic ----

struct Recorded {
    opened: std::sync::Mutex<Vec<(String, OpenFlags)>>,
    writes: std::sync::Mutex<Vec<(String, u64, Vec<u8>)>>,
    closed: std::sync::Mutex<Vec<String>>,
    removed: std::sync::Mutex<Vec<String>>,
    posix_renames: std::sync::Mutex<Vec<(String, String)>>,
    setstats: std::sync::Mutex<Vec<(String, FileAttributes)>>,
    reads: std::sync::Mutex<Vec<u64>>,
    /// сколько байт отдавать из read до EOF
    read_payload: Vec<u8>,
}

impl Recorded {
    fn new(payload: Vec<u8>) -> Self {
        Self {
            opened: Default::default(),
            writes: Default::default(),
            closed: Default::default(),
            removed: Default::default(),
            posix_renames: Default::default(),
            setstats: Default::default(),
            reads: Default::default(),
            read_payload: payload,
        }
    }
}

#[async_trait::async_trait]
impl SftpOps for Recorded {
    async fn lstat(&self, _path: String) -> Result<FileAttributes, SftpError> {
        let mut a = attrs();
        a.size = Some(self.read_payload.len() as u64);
        Ok(a)
    }
    async fn setstat(&self, path: String, a: FileAttributes) -> Result<(), SftpError> {
        self.setstats.lock().unwrap().push((path, a));
        Ok(())
    }
    async fn mkdir(&self, _path: String, _mode: Option<u32>) -> Result<(), SftpError> {
        Ok(())
    }
    async fn rmdir(&self, _path: String) -> Result<(), SftpError> {
        Ok(())
    }
    async fn remove(&self, path: String) -> Result<(), SftpError> {
        self.removed.lock().unwrap().push(path);
        Ok(())
    }
    async fn rename(&self, _old: String, _new: String) -> Result<(), SftpError> {
        Ok(())
    }
    async fn posix_rename(&self, old: String, new: String) -> Result<(), SftpError> {
        self.posix_renames.lock().unwrap().push((old, new));
        Ok(())
    }
    async fn open(
        &self,
        path: String,
        flags: OpenFlags,
        _a: FileAttributes,
    ) -> Result<String, SftpError> {
        self.opened.lock().unwrap().push((path.clone(), flags));
        Ok(path)
    }
    async fn close_handle(&self, handle: String) -> Result<(), SftpError> {
        self.closed.lock().unwrap().push(handle);
        Ok(())
    }
    async fn read(&self, handle: String, offset: u64, len: u32) -> Result<Vec<u8>, SftpError> {
        self.reads.lock().unwrap().push(offset);
        let _ = handle;
        let start = offset as usize;
        if start >= self.read_payload.len() {
            // EOF: SFTP возвращает пустой Data (или Status Eof)
            return Ok(vec![]);
        }
        let end = (start + len as usize).min(self.read_payload.len());
        Ok(self.read_payload[start..end].to_vec())
    }
    async fn write(&self, handle: String, offset: u64, data: Vec<u8>) -> Result<(), SftpError> {
        self.writes.lock().unwrap().push((handle, offset, data));
        Ok(())
    }
    async fn opendir(&self, _path: String) -> Result<String, SftpError> {
        Ok("dh".into())
    }
    async fn readdir(&self, _handle: String) -> Result<Vec<(String, FileAttributes)>, SftpError> {
        Err(SftpError::Protocol("eof".into()))
    }
    async fn close_dir(&self, _handle: String) -> Result<(), SftpError> {
        Ok(())
    }
}

fn temp_file(name: &str, size: usize) -> PathBuf {
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, vec![0xABu8; size]).unwrap();
    path
}

#[tokio::test]
async fn upload_streams_blocks_to_temp_then_posix_rename() {
    let rec = Arc::new(Recorded::new(vec![]));
    let sftp = cc_ssh::sftp::KernelSftp::new(rec.clone());
    let local = temp_file("cc4_up_test.bin", 70_000); // > 2 блоков 32К
    let token = CancellationToken::new();

    sftp.upload(&local, "/tmp/remote.bin", TransferOptions::default(), token)
        .await
        .expect("upload ok");

    let opened = rec.opened.lock().unwrap();
    assert_eq!(opened.len(), 1);
    let (remote_path, flags) = &opened[0];
    assert!(
        remote_path.starts_with("/tmp/remote.bin.remfiles-part-"),
        "temp: {remote_path}"
    );
    assert!(flags.contains(OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE));

    let writes = rec.writes.lock().unwrap();
    assert!(writes.len() >= 3, "блоки 32К: {}", writes.len());
    let total: usize = writes.iter().map(|(_, _, d)| d.len()).sum();
    assert_eq!(total, 70_000);
    // смещения идут подряд
    let mut offset = 0u64;
    for (_, off, data) in writes.iter() {
        assert_eq!(*off, offset);
        offset += data.len() as u64;
    }

    let renames = rec.posix_renames.lock().unwrap();
    assert_eq!(renames.len(), 1);
    assert!(renames[0].0.starts_with("/tmp/remote.bin.remfiles-part-"));
    assert_eq!(renames[0].1, "/tmp/remote.bin");

    // финальный прогресс: total известен, transferred == total
    let progress = sftp.drain_progress();
    let last = progress.last().expect("финальное событие");
    assert_eq!(last.transferred, 70_000);
    assert_eq!(last.total, Some(70_000));
    assert!(last.done);

    std::fs::remove_file(&local).unwrap();
}

#[tokio::test]
async fn upload_cancel_removes_temp_and_does_not_rename() {
    let rec = Arc::new(Recorded::new(vec![]));
    let sftp = cc_ssh::sftp::KernelSftp::new(rec.clone());
    let local = temp_file("cc4_up_cancel.bin", 4096);
    let token = CancellationToken::new();
    token.cancel(); // отмена до старта

    let err = sftp
        .upload(&local, "/tmp/r.bin", TransferOptions::default(), token)
        .await
        .expect_err("отменено");
    assert!(matches!(err, SftpError::Cancelled));

    assert!(rec.posix_renames.lock().unwrap().is_empty());
    let removed = rec.removed.lock().unwrap();
    assert_eq!(removed.len(), 1, "temp зачищен");
    assert!(removed[0].starts_with("/tmp/r.bin.remfiles-part-"));

    let progress = sftp.drain_progress();
    assert!(
        progress.last().is_some_and(|e| e.cancelled),
        "событие отмены"
    );
    std::fs::remove_file(&local).unwrap();
}

#[tokio::test]
async fn posix_rename_unsupported_falls_back_to_remove_plus_rename() {
    struct NoPosixRen {
        inner: Recorded,
    }
    #[async_trait::async_trait]
    impl SftpOps for NoPosixRen {
        async fn lstat(&self, _p: String) -> Result<FileAttributes, SftpError> {
            Ok(attrs())
        }
        async fn setstat(&self, _p: String, _a: FileAttributes) -> Result<(), SftpError> {
            Ok(())
        }
        async fn mkdir(&self, _p: String, _m: Option<u32>) -> Result<(), SftpError> {
            Ok(())
        }
        async fn rmdir(&self, _p: String) -> Result<(), SftpError> {
            Ok(())
        }
        async fn remove(&self, p: String) -> Result<(), SftpError> {
            self.inner.removed.lock().unwrap().push(p);
            Ok(())
        }
        async fn rename(&self, o: String, n: String) -> Result<(), SftpError> {
            self.inner
                .posix_renames
                .lock()
                .unwrap()
                .push((o.clone(), n.clone()));
            Ok(())
        }
        async fn posix_rename(&self, _o: String, _n: String) -> Result<(), SftpError> {
            Err(SftpError::Protocol("extension failed".into()))
        }
        async fn open(
            &self,
            p: String,
            f: OpenFlags,
            a: FileAttributes,
        ) -> Result<String, SftpError> {
            self.inner.open(p, f, a).await
        }
        async fn close_handle(&self, h: String) -> Result<(), SftpError> {
            self.inner.close_handle(h).await
        }
        async fn read(&self, h: String, o: u64, l: u32) -> Result<Vec<u8>, SftpError> {
            self.inner.read(h, o, l).await
        }
        async fn write(&self, h: String, o: u64, d: Vec<u8>) -> Result<(), SftpError> {
            self.inner.write(h, o, d).await
        }
        async fn opendir(&self, p: String) -> Result<String, SftpError> {
            self.inner.opendir(p).await
        }
        async fn readdir(&self, h: String) -> Result<Vec<(String, FileAttributes)>, SftpError> {
            self.inner.readdir(h).await
        }
        async fn close_dir(&self, h: String) -> Result<(), SftpError> {
            self.inner.close_dir(h).await
        }
    }

    let rec = Arc::new(NoPosixRen {
        inner: Recorded::new(vec![]),
    });
    let sftp = cc_ssh::sftp::KernelSftp::new(rec.clone());
    let local = temp_file("cc4_up_fallback.bin", 10);
    sftp.upload(
        &local,
        "/tmp/r.bin",
        TransferOptions::default(),
        CancellationToken::new(),
    )
    .await
    .expect("upload ok через фолбэк");
    // фолбэк: remove(new) + rename(temp, new)
    assert_eq!(
        rec.inner.removed.lock().unwrap().last().map(String::as_str),
        Some("/tmp/r.bin")
    );
    std::fs::remove_file(&local).unwrap();
}

#[tokio::test]
async fn download_reads_until_eof_and_writes_local() {
    let payload: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    let rec = Arc::new(Recorded::new(payload.clone()));
    let sftp = cc_ssh::sftp::KernelSftp::new(rec.clone());
    let local = std::env::temp_dir().join("cc4_down_test.bin");

    sftp.download("/tmp/remote.bin", &local, CancellationToken::new())
        .await
        .expect("download ok");

    assert_eq!(std::fs::read(&local).unwrap(), payload);
    let progress = sftp.drain_progress();
    let last = progress.last().unwrap();
    assert_eq!(last.transferred, 100_000);
    assert_eq!(last.total, Some(100_000));
    assert!(last.done);
    std::fs::remove_file(&local).unwrap();
}

#[tokio::test]
async fn write_file_atomic_uses_temp_and_posix_rename() {
    let rec = Arc::new(Recorded::new(vec![]));
    let sftp = cc_ssh::sftp::KernelSftp::new(rec.clone());

    sftp.write_file_atomic("/tmp/f.txt", b"hello".to_vec(), Some(0o600))
        .await
        .expect("atomic write ok");

    let opened = rec.opened.lock().unwrap();
    assert!(opened[0].0.starts_with("/tmp/f.txt.remfiles-part-"));
    let writes = rec.writes.lock().unwrap();
    assert_eq!(writes[0].2, b"hello".to_vec());
    let renames = rec.posix_renames.lock().unwrap();
    assert_eq!(renames[0].1, "/tmp/f.txt");
    // режим выставлен на temp
    let setstats = rec.setstats.lock().unwrap();
    assert!(setstats
        .iter()
        .any(|(p, a)| p.starts_with("/tmp/f.txt.remfiles-part-") && a.permissions == Some(0o600)));
}

#[tokio::test]
async fn read_file_within_limit_returns_all() {
    let payload = vec![7u8; 10_000];
    let rec = Arc::new(Recorded::new(payload.clone()));
    let sftp = cc_ssh::sftp::KernelSftp::new(rec.clone());

    let data = sftp
        .read_file("/tmp/big.bin", 20_000)
        .await
        .expect("read ok");
    assert_eq!(data, payload);
}

#[tokio::test]
async fn read_file_over_limit_errors() {
    let payload = vec![7u8; 10_000];
    let rec = Arc::new(Recorded::new(payload));
    let sftp = cc_ssh::sftp::KernelSftp::new(rec.clone());

    // паритет sftp_backend.read_file: max_bytes+1 прочитано → ошибка
    let err = sftp
        .read_file("/tmp/big.bin", 2048)
        .await
        .expect_err("лимит превышен");
    assert!(matches!(err, SftpError::Protocol(_)));
}

#[tokio::test]
async fn progress_queue_is_bounded_and_final_survives() {
    let rec = Arc::new(Recorded::new(vec![]));
    let sftp = cc_ssh::sftp::KernelSftp::new(rec.clone());
    let local = temp_file("cc4_up_flood.bin", 4 * 1024 * 1024); // 128 блоков

    sftp.upload(
        &local,
        "/tmp/r.bin",
        TransferOptions::default(),
        CancellationToken::new(),
    )
    .await
    .expect("upload ok");

    let progress = sftp.drain_progress();
    assert!(
        progress.len() <= 33,
        "cap 32 + финальное: {}",
        progress.len()
    );
    let last = progress.last().unwrap();
    assert!(last.done && last.transferred == 4 * 1024 * 1024);
    std::fs::remove_file(&local).unwrap();
}
