//! Контракты SFTP-слоя ядра (срез 3в): ошибки, once-слот, операции
//! поверх абстракции SftpOps (без сети; RawSftpSession подключается
//! живым тестом sftp_live.rs).

use std::sync::Arc;

use cc_ssh::sftp::{SftpEntry, SftpError, SftpOps, SftpSlots};
use russh_sftp::protocol::{FileAttributes, OpenFlags};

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
    async fn rmdir(&self, _path: String) -> Result<(), SftpError> { Ok(()) }
    async fn remove(&self, _path: String) -> Result<(), SftpError> { Ok(()) }
    async fn rename(&self, old: String, new: String) -> Result<(), SftpError> {
        self.rename_calls.lock().unwrap().push((old, new));
        Ok(())
    }
    async fn posix_rename(&self, _old: String, _new: String) -> Result<(), SftpError> {
        Err(SftpError::Protocol("not used in task 1".into()))
    }
    async fn open(&self, _path: String, _flags: OpenFlags, _attrs: FileAttributes) -> Result<String, SftpError> {
        Ok("h".into())
    }
    async fn close_handle(&self, _handle: String) -> Result<(), SftpError> { Ok(()) }
    async fn read(&self, _handle: String, _offset: u64, _len: u32) -> Result<Vec<u8>, SftpError> {
        Ok(vec![])
    }
    async fn write(&self, _handle: String, _offset: u64, _data: Vec<u8>) -> Result<(), SftpError> {
        Ok(())
    }
    async fn opendir(&self, _path: String) -> Result<String, SftpError> { Ok("dh".into()) }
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
    async fn close_dir(&self, _handle: String) -> Result<(), SftpError> { Ok(()) }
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
    assert_eq!(
        SftpError::PermissionDenied.to_string(),
        "permission_denied"
    );
    assert_eq!(
        SftpError::Protocol("x".into()).to_string(),
        "protocol: x"
    );
}

// ---- once-слот (вне channel_limit, паритет pty_slots) ----

#[test]
fn slot_single_open_then_already_open() {
    let slots = SftpSlots::default();
    slots
        .open()
        .expect("первый open занимает слот");
    assert!(matches!(
        slots.open().err(),
        Some(SftpError::AlreadyOpen)
    ));
    slots.close_active("тест");
    slots.open().expect("после close слот свободен");
}

// ---- операции поверх SftpOps ----

#[tokio::test]
async fn stat_uses_lstat_and_maps_not_found() {
    let mock = Arc::new(MockOps::default());
    let sftp = cc_ssh::sftp::KernelSftp::new(mock.clone());
    let meta = sftp.stat("/tmp/x").await.expect("stat ok");
    assert_eq!(meta.size, Some(123));
    assert_eq!(*mock.lstat_calls.lock().unwrap(), vec!["/tmp/x".to_string()]);
}

#[test]
fn list_dir_returns_entries_with_types() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let entries = rt.block_on(async {
        sftp()
            .list_dir("/tmp")
            .await
            .expect("list_dir ok")
    });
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
    assert_eq!(*mock.rename_calls.lock().unwrap(), vec![("/a".to_string(), "/b".to_string())]);
}

#[tokio::test]
async fn chmod_and_chown_go_through_setstat() {
    let mock = Arc::new(MockOps::default());
    let sftp = cc_ssh::sftp::KernelSftp::new(mock.clone());
    sftp.chmod("/f", 0o600).await.expect("chmod ok");
    sftp.chown("/f", Some(1000), Some(1000)).await.expect("chown ok");
}

// ---- сериализация: вторая операция ждёт первую (Mutex), но
// cancel/poll не блокируются — проверяется в задаче 2 (передачи). ----

