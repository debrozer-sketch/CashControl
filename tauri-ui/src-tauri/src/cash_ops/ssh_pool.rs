use std::collections::HashMap;
use std::sync::Arc;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use cc_ssh::{AutoTrustGate, EventBus, HostKeyGate, SshConfig, SshSession};

use super::settings::load_conn_cfg;
pub async fn connect_ssh(host: &str, data_dir: &Path) -> Result<SshSession, String> {
    let (cfg, passwords) = load_conn_cfg(data_dir);
    let known_hosts = data_dir.join("known_hosts");
    let (events, _rx) = EventBus::new(16);
    let gate: Arc<dyn HostKeyGate> = Arc::new(AutoTrustGate);
    let pw_cnt = passwords.len();
    let login = cfg.ssh_login.clone();
    let session = SshSession::new(
        SshConfig::host(host.to_string())
            .port(cfg.ssh_port)
            .login(cfg.ssh_login)
            .passwords(passwords)
            .known_hosts(known_hosts)
            .connect_timeout(Duration::from_secs_f64(cfg.connect_timeout.max(1.0)))
            .exec_timeout(Duration::from_secs_f64(cfg.timeout.max(1.0)))
            .channel_limit(4)
            .keepalive(None, 2),
        gate,
        events,
    );
    session
        .connect()
        .await
        .map_err(|e| format!("SSH ({login}, паролей={pw_cnt}, data={}): {e}", data_dir.display()))?;
    Ok(session)
}
// KiTTY/PuTTY идут «по-старинке»: без -hostkey — клиент сам подтверждает
// и хранит ключ (интерактивное окно / реестр). Наш known_hosts и builtin-
// терминал работают «по-новому», но попытка протащить отпечаток через
// командную строку у пользовательских сборок KiTTY надёжно не матчится
// (SHA256 не принимается, MD5-вариант тоже давал mismatch) — поэтому
// внешний клиент сознательно не ограничиваем.
#[allow(dead_code)]
pub(crate) fn kitty_hostkey_arg(ip: &str, port: u16, data_dir: &Path) -> Option<String> {
    let expr = if port == 22 { ip.to_string() } else { format!("[{ip}]:{port}") };
    let text = std::fs::read_to_string(data_dir.join("known_hosts")).ok()?;
    // KiTTY сверяет -hostkey против ключа, который отдал сервер. Если в
    // known_hosts несколько записей (разные алгоритмы/история перепрошивок),
    // брать только первую — гарантированный mismatch «Host Key did not
    // appear in manually configured list». Передаём ВСЕ отпечатки хоста;
    // PuTTY/KiTTY принимают список через запятую и матчат любой из них.
    let fps: Vec<String> = text
        .lines()
        .filter(|l| l.split_whitespace().next() == Some(expr.as_str()))
        .filter_map(|l| {
            let mut parts = l.splitn(3, ' ');
            let _host = parts.next()?;
            let key = format!("{} {}", parts.next()?, parts.next()?);
            // KiTTY-сборки бывают со сломанным матчем SHA256-отпечатков;
            // MD5-формат «aa:bb:..» понимает любой PuTTY/KiTTY — используем его.
            Some(cc_ssh::md5_fingerprint_of_openssh(&key))
        })
        .collect();
    if fps.is_empty() {
        None
    } else {
        Some(fps.join(","))
    }
}

pub(crate) fn winscp_hostkey_arg(ip: &str, port: u16, data_dir: &Path) -> Option<String> {
    let expr = if port == 22 { ip.to_string() } else { format!("[{ip}]:{port}") };
    let text = std::fs::read_to_string(data_dir.join("known_hosts")).ok()?;
    let line = text.lines().find(|l| l.split_whitespace().next() == Some(expr.as_str()))?;
    let key = line.splitn(3, ' ').nth(1)?.to_string() + " " + line.splitn(3, ' ').nth(2)?;
    Some(format!("-hostkey={}", cc_ssh::winscp_fingerprint_of_openssh(&key)))
}

pub(crate) fn winscp_url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

static FILE_PROTO_CACHE: OnceLock<std::sync::Mutex<HashMap<String, String>>> = OnceLock::new();

pub(crate) async fn detect_winscp_proto(ip: &str, data_dir: &Path) -> String {
    let cache = FILE_PROTO_CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(p) = map.get(ip) {
            return p.clone();
        }
    }
    let proto = match connect_ssh(ip, data_dir).await {
        Ok(session) => {
            let probe = session
                .exec(
                    "test -e /etc/sysconfig/tcedir; echo TCDIR_RC=$?",
                    Some(Duration::from_secs(8)),
                )
                .await;
            let out = probe
                .as_ref()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            session.disconnect().await;
            if out.lines().any(|l| l.trim() == "TCDIR_RC=0") {
                "scp".to_string()
            } else {
                "sftp".to_string()
            }
        }
        Err(_) => "sftp".to_string(),
    };
    if let Ok(mut map) = cache.lock() {
        map.insert(ip.to_string(), proto.clone());
    }
    proto
}
