use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cc_kernel::hosts::{self, HostKeyEntry};
use fs2::FileExt;

pub use cc_kernel::hosts::HostKeyDecision;

const LOCK_DEADLINE: Duration = Duration::from_secs(2);
const LOCK_POLL: Duration = Duration::from_millis(20);

pub struct KnownHosts {
    path: PathBuf,
}

pub type Result<T> = std::io::Result<T>;

pub struct LockGuard {
    _file: fs::File,
}

impl KnownHosts {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_text(&self) -> String {
        fs::read_to_string(&self.path).unwrap_or_default()
    }

    fn entries(&self) -> Vec<HostKeyEntry> {
        hosts::parse_entries(&self.read_text())
    }

    pub(crate) fn lines(&self) -> Vec<(String, String)> {
        self.entries()
            .into_iter()
            .map(|entry| (entry.host, entry.key))
            .collect()
    }

    pub fn has_entry(&self, host: &str, port: u16) -> bool {
        hosts::has_entry(&self.entries(), host, port)
    }

    pub fn acquire_lock(&self) -> Result<LockGuard> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock_path = self.path.with_extension("lock");
        let file = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        let deadline = Instant::now() + LOCK_DEADLINE;
        loop {
            if file.try_lock_exclusive().is_ok() {
                return Ok(LockGuard { _file: file });
            }
            if Instant::now() >= deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "known_hosts занят другим процессом (deadline 2с)",
                ));
            }
            std::thread::sleep(LOCK_POLL);
        }
    }

    pub fn decide(&self, host: &str, port: u16, key_openssh: &str) -> HostKeyDecision {
        hosts::decide(&self.entries(), host, port, key_openssh)
    }

    pub fn record(&self, host: &str, port: u16, key_openssh: &str) -> Result<()> {
        let _lock = self.acquire_lock()?;
        let text = self.read_text();
        let entries = hosts::parse_entries(&text);
        match hosts::merge_record(&entries, host, port, key_openssh) {
            None => Ok(()),
            Some(records) => {
                let foreign = hosts::foreign_lines(&text);
                self.write_all(&records, &foreign)
            }
        }
    }

    pub fn forget(&self, host: &str, port: u16) -> Result<usize> {
        let _lock = self.acquire_lock()?;
        let text = self.read_text();
        let entries = hosts::parse_entries(&text);
        let (kept, removed) = hosts::forget_entries(&entries, host, port);
        let foreign = hosts::foreign_lines(&text);
        self.write_all(&kept, &foreign)?;
        Ok(removed)
    }

    fn write_all(&self, records: &[HostKeyEntry], foreign: &[String]) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("tmp");
        {
            let mut file = fs::File::create(&tmp)?;
            let text = hosts::render_file(records, foreign);
            file.write_all(text.as_bytes())?;
            file.flush()?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &self.path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cc4-kh-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const KEY_A: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFirst";
    const KEY_B: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAISecond";

    #[test]
    fn first_use_then_trusted() {
        let dir = temp_dir("flow");
        let kh = KnownHosts::new(dir.join("known_hosts"));

        assert_eq!(kh.decide("10.0.0.5", 22, KEY_A), HostKeyDecision::FirstUse);
        kh.record("10.0.0.5", 22, KEY_A).unwrap();
        assert_eq!(kh.decide("10.0.0.5", 22, KEY_A), HostKeyDecision::Trusted);
    }

    #[test]
    fn mismatch_on_changed_key() {
        let dir = temp_dir("mismatch");
        let kh = KnownHosts::new(dir.join("known_hosts"));
        kh.record("10.0.0.5", 22, KEY_A).unwrap();

        assert_eq!(kh.decide("10.0.0.5", 22, KEY_B), HostKeyDecision::Mismatch);
        assert_eq!(kh.decide("10.0.0.5", 22, KEY_B), HostKeyDecision::Mismatch);
    }

    #[test]
    fn identical_record_not_duplicated() {
        let dir = temp_dir("dedup");
        let path = dir.join("known_hosts");
        let kh = KnownHosts::new(&path);
        kh.record("10.0.0.5", 22, KEY_A).unwrap();
        kh.record("10.0.0.5", 22, KEY_A).unwrap();
        kh.record("10.0.0.5", 22, KEY_A).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 1, "текст: {text}");
    }

    #[test]
    fn one_line_per_host_expr_on_rotation() {
        let dir = temp_dir("rotate");
        let path = dir.join("known_hosts");
        let kh = KnownHosts::new(&path);
        kh.record("10.0.0.5", 22, KEY_A).unwrap();
        kh.record("10.0.0.5", 22, KEY_B).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 1, "текст: {text}");
        assert!(text.contains("AAAAISecond"), "текст: {text}");
        assert_eq!(kh.decide("10.0.0.5", 22, KEY_B), HostKeyDecision::Trusted);
    }

    #[test]
    fn non_standard_port_gets_bracketed_expression() {
        let dir = temp_dir("port");
        let path = dir.join("known_hosts");
        let kh = KnownHosts::new(&path);
        kh.record("10.0.0.5", 2222, KEY_A).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("[10.0.0.5]:2222 "), "текст: {text}");
        assert_eq!(kh.decide("10.0.0.5", 2222, KEY_A), HostKeyDecision::Trusted);
        assert_eq!(kh.decide("10.0.0.5", 22, KEY_A), HostKeyDecision::FirstUse);
    }

    #[test]
    fn hashed_and_foreign_lines_are_tolerated() {
        let dir = temp_dir("foreign");
        let path = dir.join("known_hosts");
        fs::write(
            &path,
            "|1|hashedentry= ssh-ed25519 AAAAoldformat\n10.0.0.9 ssh-rsa AAAAotherhost\n",
        )
        .unwrap();
        let kh = KnownHosts::new(&path);

        assert_eq!(kh.decide("10.0.0.5", 22, KEY_A), HostKeyDecision::FirstUse);
        kh.record("10.0.0.5", 22, KEY_A).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 3);
    }

    #[test]
    fn record_is_atomic_no_tmp_left() {
        let dir = temp_dir("atomic");
        let path = dir.join("known_hosts");
        fs::write(&path, "10.0.0.9 ssh-rsa AAAAotherhost\n").unwrap();
        let kh = KnownHosts::new(&path);

        kh.record("10.0.0.5", 22, KEY_A).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("AAAAotherhost"));
        assert!(text.contains("AAAAIFirst"));
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "остатки: {leftovers:?}");
    }

    #[test]
    fn forget_removes_only_target_host() {
        let dir = temp_dir("forget");
        let path = dir.join("known_hosts");
        let kh = KnownHosts::new(&path);
        kh.record("10.0.0.5", 22, KEY_A).unwrap();
        kh.record("10.0.0.9", 22, KEY_B).unwrap();

        assert_eq!(kh.forget("10.0.0.5", 22).unwrap(), 1);
        assert_eq!(kh.decide("10.0.0.5", 22, KEY_A), HostKeyDecision::FirstUse);
        assert_eq!(kh.decide("10.0.0.9", 22, KEY_B), HostKeyDecision::Trusted);
        assert_eq!(kh.forget("10.0.0.5", 22).unwrap(), 0);
    }

    #[test]
    fn lock_rejects_concurrent_writer() {
        let dir = temp_dir("lock");
        let path = dir.join("known_hosts");
        let kh = KnownHosts::new(&path);
        kh.record("10.0.0.5", 22, KEY_A).unwrap();

        let guard = kh.acquire_lock().unwrap();
        let err = kh.record("10.0.0.9", 22, KEY_B).unwrap_err();
        assert!(err.to_string().contains("занят"), "ошибка: {err}");
        drop(guard);

        kh.record("10.0.0.9", 22, KEY_B).unwrap();
        assert_eq!(kh.decide("10.0.0.9", 22, KEY_B), HostKeyDecision::Trusted);
    }

    #[test]
    fn has_entry_tracks_host_expression() {
        let dir = temp_dir("has-entry");
        let path = dir.join("known_hosts");
        let kh = KnownHosts::new(&path);
        assert!(!kh.has_entry("10.0.0.5", 22));
        kh.record("10.0.0.5", 22, KEY_A).unwrap();
        assert!(kh.has_entry("10.0.0.5", 22));
        assert!(!kh.has_entry("10.0.0.5", 2222));
    }

    #[test]
    fn same_key_on_different_host_is_recorded() {
        let dir = temp_dir("cloned-images");
        let path = dir.join("known_hosts");
        let kh = KnownHosts::new(&path);
        kh.record("10.0.0.5", 22, KEY_A).unwrap();
        kh.record("10.0.0.6", 22, KEY_A).unwrap();
        assert_eq!(kh.decide("10.0.0.6", 22, KEY_A), HostKeyDecision::Trusted);
    }
}
