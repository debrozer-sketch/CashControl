//! Хранилище хост-ключей (TOFU) — один файл на приложение.
//! Формат — строки OpenSSH: `<host-expr> <openssh-public-key>`,
//! совместим с known_hosts из _3 и OpenSSH. Чужие и хэшированные
//! строки пропускаются при чтении, но сохраняются при записи.
//!
//! Паритет _3: ровно одна строка на host_expr (ротация ключа
//! перезаписывает старую), запись атомарная (tmp+rename) и только под
//! межпроцессной блокировкой (deadline 2с — без захвата файл не
//! трогается вовсе).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fs2::FileExt;

const LOCK_DEADLINE: Duration = Duration::from_secs(2);
const LOCK_POLL: Duration = Duration::from_millis(20);

/// Решение по ключу сервера в текущем handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyDecision {
    /// Ключ совпадает с записанным.
    Trusted,
    /// Первый контакт: ключ новый — решение за пользователем (диалог).
    FirstUse,
    /// Ключ не совпадает с записанным: возможен MITM или переустановка.
    Mismatch,
}

pub struct KnownHosts {
    path: PathBuf,
}

pub type Result<T> = std::io::Result<T>;

fn host_expr(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

/// Хранитель межпроцессной блокировки файла. Освобождается drop'ом.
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

    /// Строки файла: (host_expr, ключ целиком). Мусорные строки
    /// пропускаются — чужие known_hosts могут содержать хэшированные
    /// записи OpenSSH.
    pub(crate) fn lines(&self) -> Vec<(String, String)> {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        text.lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() || line.starts_with('|') || line.starts_with('#') {
                    return None; // хэшированные/комментарии — не наш формат
                }
                let (expr, key) = line.split_once(' ')?;
                Some((expr.to_string(), key.to_string()))
            })
            .collect()
    }

    pub fn has_entry(&self, host: &str, port: u16) -> bool {
        let expr = host_expr(host, port);
        self.lines().iter().any(|(e, _)| e == &expr)
    }

    /// Захват межпроцессной блокировки (deadline 2с) на sidecar-файле
    /// `known_hosts.lock` — на Windows rename поверх открытого файла
    /// даёт sharing violation, поэтому lock не держит сам known_hosts.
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
        let expr = host_expr(host, port);
        let mut has_record = false;
        for (recorded_expr, recorded_key) in self.lines() {
            if recorded_expr == expr {
                has_record = true;
                if recorded_key == key_openssh {
                    return HostKeyDecision::Trusted;
                }
            }
        }
        if has_record {
            HostKeyDecision::Mismatch
        } else {
            HostKeyDecision::FirstUse
        }
    }

    /// Запись ключа первого контакта. Атомарная: весь файл читается,
    /// строка на host_expr перезаписывается, результат — tmp+rename
    /// под межпроцессной блокировкой. Чужие строки сохраняются.
    pub fn record(&self, host: &str, port: u16, key_openssh: &str) -> Result<()> {
        let _lock = self.acquire_lock()?;
        let expr = host_expr(host, port);
        let mut records: Vec<(String, String)> = Vec::new();
        let mut foreign: Vec<String> = Vec::new();
        let mut replaced = false;
        for (recorded_expr, recorded_key) in self.lines() {
            if recorded_expr == expr {
                if recorded_key == key_openssh {
                    return Ok(());
                }
                if !replaced {
                    records.push((expr.clone(), key_openssh.to_string()));
                    replaced = true;
                }
                continue;
            }
            records.push((recorded_expr, recorded_key));
        }
        if !replaced {
            records.push((expr.clone(), key_openssh.to_string()));
        }
        // Чужие (непарсируемые) строки — не терять.
        if let Ok(text) = fs::read_to_string(&self.path) {
            for line in text.lines() {
                let line = line.trim();
                if !line.is_empty() && (line.starts_with('|') || line.starts_with('#')) {
                    foreign.push(line.to_string());
                }
            }
        }
        self.write_all(&records, &foreign)
    }

    /// Удаление записей хоста — действие пользователя после явного
    /// подтверждения смены ключа (подозрение на MITM, переустановка).
    pub fn forget(&self, host: &str, port: u16) -> Result<usize> {
        let _lock = self.acquire_lock()?;
        let expr = host_expr(host, port);
        let kept: Vec<(String, String)> = self
            .lines()
            .into_iter()
            .filter(|(e, _)| *e != expr)
            .collect();
        let removed = self.lines().len() - kept.len();
        let foreign: Vec<String> = fs::read_to_string(&self.path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let l = l.trim();
                if !l.is_empty() && (l.starts_with('|') || l.starts_with('#')) {
                    Some(l.to_string())
                } else {
                    None
                }
            })
            .collect();
        self.write_all(&kept, &foreign)?;
        Ok(removed)
    }

    fn write_all(&self, records: &[(String, String)], foreign: &[String]) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("tmp");
        {
            let mut file = fs::File::create(&tmp)?;
            for (expr, key) in records {
                writeln!(file, "{expr} {key}")?;
            }
            for line in foreign {
                writeln!(file, "{line}")?;
            }
            file.flush()?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &self.path)?;
        // Паритет _3: на posix файл с ключами читается только владельцем.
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
        // Повторная запись чужого ключа не происходит сама: record
        // вызывается только на решении FirstUse.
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
        // Паритет _3: ровно одна строка на host_expr (ротация ключа
        // перезаписывает старую запись).
        let dir = temp_dir("rotate");
        let path = dir.join("known_hosts");
        let kh = KnownHosts::new(&path);
        kh.record("10.0.0.5", 22, KEY_A).unwrap();
        kh.record("10.0.0.5", 22, KEY_B).unwrap(); // допускаем принудительно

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
        // Другой порт того же хоста — другой ключ.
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
        // Чужие строки не потеряны.
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 3);
    }

    #[test]
    fn record_is_atomic_no_tmp_left() {
        // Атомарная запись: tmp+rename, в каталоге не остаётся .tmp.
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
        // Межпроцессная блокировка: пока lock держим сами, вторая
        // запись получает ошибку занятости, файл не трогается.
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
