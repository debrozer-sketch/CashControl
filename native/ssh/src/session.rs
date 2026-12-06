
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use russh::client::{self, Handle};
use russh::keys::key::PublicKey;
use russh::keys::PublicKeyBase64;
use russh::{ChannelMsg, Disconnect};
use thiserror::Error;
use tokio::sync::{mpsc, Mutex, Semaphore};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::known_hosts::{HostKeyDecision, KnownHosts};
use crate::pty::{open_pty, PtyError, PtySession};
use russh_sftp::client::rawsession::RawSftpSession;

fn key_openssh(key: &PublicKey) -> String {
    format!("{} {}", key.name(), key.public_key_base64())
}

fn key_bits(key: &PublicKey) -> u32 {
    match key {
        PublicKey::Ed25519(_) => 256,
        PublicKey::RSA { key, .. } => {
            let rsa: russh_keys::protocol::RsaPublicKey<'_> = key.into();
            (rsa.modulus.len() * 8) as u32
        }
        PublicKey::EC { key } => match key.ident() {
            "nistp384" => 384,
            "nistp521" => 521,
            _ => 256,
        },
    }
}

#[derive(Debug, Clone)]
pub struct ExecResult {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl ExecResult {
    pub fn ok(&self) -> bool {
        self.exit_code == 0
    }

    pub fn decode(bytes: &[u8]) -> String {
        match std::str::from_utf8(bytes) {
            Ok(text) => text.to_string(),
            Err(_) => {
                let (decoded, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
                decoded.into_owned()
            }
        }
    }

    pub fn stdout_str(&self) -> String {
        Self::decode(&self.stdout)
    }

    pub fn stderr_str(&self) -> String {
        Self::decode(&self.stderr)
    }
}

#[derive(Default)]
pub struct LineDecoder {
    tail: Vec<u8>,
}

impl LineDecoder {
        pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.tail.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(pos) = self.tail.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = self.tail.drain(..=pos).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            lines.push(ExecResult::decode(&line));
        }
        lines
    }

        pub fn flush(&mut self) -> Option<String> {
        if self.tail.is_empty() {
            return None;
        }
        Some(ExecResult::decode(&std::mem::take(&mut self.tail)))
    }
}

#[derive(Debug, Error)]
pub enum SshError {
    #[error("Аутентификация не прошла после {attempts} попыток")]
    AuthFailed { attempts: usize },
    #[error("Ключ хоста {host} не совпадает с записанным в known_hosts: возможна атака (MITM) или переустановка образа")]
    HostKeyMismatch { host: String },
    #[error("Таймаут подключения к {host}")]
    ConnectTimeout { host: String },
    #[error("Таймаут выполнения команды")]
    CommandTimeout,
    #[error("Соединение потеряно: {0}")]
    Disconnected(String),
    #[error("Ошибка транспорта: {0}")]
    Transport(String),
}

impl From<russh::Error> for SshError {
    fn from(err: russh::Error) -> Self {
        SshError::Transport(err.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateVerdict {
        Accept,
        Reject,
        ForgetAndAccept,
}

#[async_trait]
pub trait HostKeyGate: Send + Sync + 'static {
    async fn decide(
        &self,
        decision: HostKeyDecision,
        expected_fingerprint: Option<String>,
        algorithm: String,
        bits: u32,
        actual_fingerprint: String,
    ) -> GateVerdict;
}

pub struct StrictGate;

#[async_trait]
impl HostKeyGate for StrictGate {
    async fn decide(
        &self,
        decision: HostKeyDecision,
        _expected: Option<String>,
        _algorithm: String,
        _bits: u32,
        _actual: String,
    ) -> GateVerdict {
        match decision {
            HostKeyDecision::Trusted => GateVerdict::Accept,
            _ => GateVerdict::Reject,
        }
    }
}

pub struct AutoTrustGate;

#[async_trait]
impl HostKeyGate for AutoTrustGate {
    async fn decide(
        &self,
        decision: HostKeyDecision,
        _expected: Option<String>,
        _algorithm: String,
        _bits: u32,
        _actual: String,
    ) -> GateVerdict {
        match decision {
            HostKeyDecision::Mismatch => GateVerdict::Reject,
            _ => GateVerdict::Accept,
        }
    }
}

#[derive(Debug, Clone)]
pub enum SshEvent {
        HostKey {
        decision: HostKeyDecision,
        expected_fingerprint: Option<String>,
        algorithm: String,
        bits: u32,
        actual_fingerprint: String,
    },
        StreamLine { id: u64, line: String },
            StreamEnd {
        id: u64,
        exit_code: i32,
        stderr: String,
    },
        Disconnected { reason: String },
}

#[derive(Clone)]
pub struct EventBus {
    tx: mpsc::Sender<SshEvent>,
}

impl EventBus {
    pub fn new(capacity: usize) -> (Self, mpsc::Receiver<SshEvent>) {
        let (tx, rx) = mpsc::channel(capacity.max(1));
        (Self { tx }, rx)
    }

    pub async fn send(&self, event: SshEvent) {
        let _ = self.tx.send(event).await;
    }
}

pub(crate) struct Shared {
    pub(crate) token: CancellationToken,
    pub(crate) handle: Mutex<Option<Arc<Handle<TofuHandler>>>>,
            has_handle: AtomicBool,
    disconnected: AtomicBool,
    events: EventBus,
            pub(crate) pty_slots: crate::pty::PtySlots,
            pub(crate) sftp_slots: crate::sftp::SftpSlots,
}

pub(crate) struct TofuHandler {
    known_hosts: KnownHosts,
    host: String,
    port: u16,
    gate: Arc<dyn HostKeyGate>,
    shared: Arc<Shared>,
}

impl TofuHandler {
    fn expected_fingerprint(&self) -> Option<String> {
        let expr = host_expr_of(&self.host, self.port);
        self.known_hosts
            .lines()
            .into_iter()
            .find_map(|(e, key)| (e == expr).then(|| fingerprint_of_openssh(&key)))
    }
}

#[async_trait]
impl client::Handler for TofuHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKey,
    ) -> Result<bool, Self::Error> {
        let actual = key_openssh(server_public_key);
        let decision = self.known_hosts.decide(&self.host, self.port, &actual);
        let algorithm = server_public_key.name().to_string();
        let bits = key_bits(server_public_key);
        let actual_fp = fingerprint_of_openssh(&actual);
        let expected_fp = self.expected_fingerprint();
                        self.shared
            .events
            .send(SshEvent::HostKey {
                decision: decision.clone(),
                expected_fingerprint: expected_fp.clone(),
                algorithm: algorithm.clone(),
                bits,
                actual_fingerprint: actual_fp.clone(),
            })
            .await;
        match self
            .gate
            .decide(decision, expected_fp, algorithm, bits, actual_fp.clone())
            .await
        {
            GateVerdict::Reject => Ok(false),
            GateVerdict::ForgetAndAccept => {
                self.known_hosts
                    .forget(&self.host, self.port)
                    .and_then(|_| self.known_hosts.record(&self.host, self.port, &actual))
                    .map_err(russh::Error::IO)?;
                Ok(true)
            }
            GateVerdict::Accept => {
                if self.known_hosts.decide(&self.host, self.port, &actual)
                    == HostKeyDecision::FirstUse
                {
                    self.known_hosts
                        .record(&self.host, self.port, &actual)
                        .map_err(russh::Error::IO)?;
                }
                Ok(true)
            }
        }
    }

    async fn disconnected(
        &mut self,
        reason: client::DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        let text = match &reason {
            client::DisconnectReason::ReceivedDisconnect(_) => {
                "сервер разорвал соединение".to_string()
            }
            client::DisconnectReason::Error(err) => format!("ошибка транспорта: {err}"),
        };
        self.shared.disconnected.store(true, Ordering::SeqCst);
                        self.shared.pty_slots.close_active(&text);
        self.shared
            .events
            .send(SshEvent::Disconnected { reason: text })
            .await;
        Ok(())
    }
}

fn host_expr_of(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

pub fn fingerprint_of_openssh(openssh: &str) -> String {
    let Some((_, blob)) = openssh.split_once(' ') else {
        return "SHA256:unknown".to_string();
    };
    let Ok(decoded) = base64_decode_std(blob) else {
        return "SHA256:unknown".to_string();
    };
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(&decoded);
    format!(
        "SHA256:{}",
        data_encoding::BASE64_NOPAD.encode(digest.as_slice())
    )
}

pub fn md5_fingerprint_of_openssh(openssh: &str) -> String {
    let Some((_, blob)) = openssh.split_once(' ') else {
        return "md5:unknown".to_string();
    };
    let Ok(decoded) = base64_decode_std(blob) else {
        return "md5:unknown".to_string();
    };
    use md5::{Digest, Md5};
    let digest = Md5::digest(&decoded);
    let hex: Vec<String> = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex.join(":")
}

pub fn winscp_fingerprint_of_openssh(openssh: &str) -> String {
    let Some((_algo_part, blob)) = openssh.split_once(' ') else {
        return fingerprint_of_openssh(openssh);
    };
    let Ok(decoded) = base64_decode_std(blob) else {
        return fingerprint_of_openssh(openssh);
    };
    let mut pos = 0usize;
    let read_string = |buf: &[u8], pos: &mut usize| -> Option<Vec<u8>> {
        if buf.len() < *pos + 4 {
            return None;
        }
        let len = u32::from_be_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], buf[*pos + 3]]) as usize;
        *pos += 4;
        if buf.len() < *pos + len {
            return None;
        }
        let out = buf[*pos..*pos + len].to_vec();
        *pos += len;
        Some(out)
    };
    let algo = match read_string(&decoded, &mut pos) {
        Some(a) => String::from_utf8_lossy(&a).to_string(),
        None => return fingerprint_of_openssh(openssh),
    };
    let bits = match algo.as_str() {
        "ssh-rsa" => {
            let Some(_e) = read_string(&decoded, &mut pos) else {
                return fingerprint_of_openssh(openssh);
            };
            let Some(n) = read_string(&decoded, &mut pos) else {
                return fingerprint_of_openssh(openssh);
            };
                                    let significant = n.iter().position(|&b| b != 0).map(|i| &n[i..]).unwrap_or(&n);
            (significant.len() * 8).to_string()
        }
        "ssh-ed25519" => {
            let Some(k) = read_string(&decoded, &mut pos) else {
                return fingerprint_of_openssh(openssh);
            };
            (k.len() * 8).to_string()
        }
        "ssh-dss" => {
            let Some(_p) = read_string(&decoded, &mut pos) else {
                return fingerprint_of_openssh(openssh);
            };
            let Some(_q) = read_string(&decoded, &mut pos) else {
                return fingerprint_of_openssh(openssh);
            };
            let Some(_g) = read_string(&decoded, &mut pos) else {
                return fingerprint_of_openssh(openssh);
            };
            let Some(y) = read_string(&decoded, &mut pos) else {
                return fingerprint_of_openssh(openssh);
            };
            (y.len() * 8).to_string()
        }
        _ => return fingerprint_of_openssh(openssh),
    };
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(&decoded);
    format!(
        "{} {} {}",
        algo,
        bits,
        data_encoding::BASE64_NOPAD.encode(digest.as_slice())
    )
}

fn base64_decode_std(input: &str) -> Result<Vec<u8>, String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut buf: u32 = 0;
    let mut bits = 0u32;
    for ch in input.bytes() {
        if ch == b'=' || ch == b'\n' || ch == b'\r' {
            continue;
        }
        let val = TABLE
            .iter()
            .position(|c| *c == ch)
            .ok_or_else(|| format!("неверный base64: {ch}"))? as u32;
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Ok(out)
}

/// Параметры SSH-сессии. Вместо 13 позиционных аргументов `SshSession::new`.
#[derive(Clone, Debug)]
pub struct SshConfig {
    pub host: String,
    pub port: u16,
    pub login: String,
    pub passwords: Vec<String>,
    pub known_hosts: std::path::PathBuf,
    pub connect_timeout: Duration,
    pub exec_timeout: Duration,
    /// Лимит одновременных exec/SCP/SFTP/PTY-каналов.
    pub channel_limit: usize,
    pub keepalive_interval: Option<Duration>,
    pub keepalive_max: usize,
    /// Пауза между попытками паролей при переборе.
    pub auth_pause: Duration,
}

impl Default for SshConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 22,
            login: "tc".into(),
            passwords: Vec::new(),
            known_hosts: std::path::PathBuf::from("known_hosts"),
            connect_timeout: Duration::from_secs(10),
            exec_timeout: Duration::from_secs(15),
            channel_limit: 4,
            keepalive_interval: None,
            keepalive_max: 3,
            auth_pause: Duration::from_secs(1),
        }
    }
}

impl SshConfig {
    pub fn host(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            ..Default::default()
        }
    }

    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub fn login(mut self, login: impl Into<String>) -> Self {
        self.login = login.into();
        self
    }

    pub fn passwords(mut self, passwords: Vec<String>) -> Self {
        self.passwords = passwords;
        self
    }

    pub fn known_hosts(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.known_hosts = path.into();
        self
    }

    pub fn connect_timeout(mut self, d: Duration) -> Self {
        self.connect_timeout = d;
        self
    }

    pub fn exec_timeout(mut self, d: Duration) -> Self {
        self.exec_timeout = d;
        self
    }

    pub fn channel_limit(mut self, n: usize) -> Self {
        self.channel_limit = n;
        self
    }

    pub fn keepalive(mut self, interval: Option<Duration>, max: usize) -> Self {
        self.keepalive_interval = interval;
        self.keepalive_max = max;
        self
    }

    pub fn auth_pause(mut self, d: Duration) -> Self {
        self.auth_pause = d;
        self
    }
}

pub struct SshSession {
    host: String,
    port: u16,
    login: String,
    passwords: Mutex<Vec<Zeroizing<String>>>,
    successful_password: Mutex<Option<Zeroizing<String>>>,
    known_hosts: KnownHosts,
    gate: Arc<dyn HostKeyGate>,
    shared: Arc<Shared>,
        channel_limit: Arc<Semaphore>,
    connect_timeout: Duration,
    exec_timeout: Duration,
        connect_lock: Arc<Mutex<()>>,
        shell: crate::shell::ShellSession,
    next_id: AtomicU64,
        auth_pause: Duration,
    keepalive_interval: Option<Duration>,
    keepalive_max: usize,
}

impl SshSession {
    pub fn new(config: SshConfig, gate: Arc<dyn HostKeyGate>, events: EventBus) -> Self {
        let SshConfig {
            host,
            port,
            login,
            passwords,
            known_hosts,
            connect_timeout,
            exec_timeout,
            channel_limit,
            keepalive_interval,
            keepalive_max,
            auth_pause,
        } = config;
        let shared = Arc::new(Shared {
            token: CancellationToken::new(),
            handle: Mutex::new(None),
            has_handle: AtomicBool::new(false),
            disconnected: AtomicBool::new(false),
            events,
            pty_slots: crate::pty::PtySlots::default(),
            sftp_slots: crate::sftp::SftpSlots::default(),
        });
        Self {
            host,
            port,
            login,
            passwords: Mutex::new(passwords.into_iter().map(Zeroizing::new).collect()),
            successful_password: Mutex::new(None),
            known_hosts: KnownHosts::new(known_hosts),
            gate,
            shared: shared.clone(),
            channel_limit: Arc::new(Semaphore::new(channel_limit.max(1))),
            connect_timeout,
            exec_timeout,
            connect_lock: Arc::new(Mutex::new(())),
            shell: crate::shell::ShellSession::new(
                shared,
                Arc::new(Semaphore::new(channel_limit.max(1))),
                exec_timeout,
            ),
            next_id: AtomicU64::new(1),
            auth_pause,
            keepalive_interval,
            keepalive_max,
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

            pub fn set_passwords(&self, passwords: Vec<String>) {
        *self.passwords.blocking_lock() = passwords.into_iter().map(Zeroizing::new).collect();
    }

            pub fn known_hosts_forget(&self) -> std::io::Result<usize> {
        self.known_hosts.forget(&self.host, self.port)
    }

    pub fn next_command_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

            pub fn is_connected(&self) -> bool {
        self.shared.has_handle.load(Ordering::SeqCst)
            && !self.shared.disconnected.load(Ordering::SeqCst)
    }

            pub fn successful_password(&self) -> Option<String> {
        self.successful_password
            .blocking_lock()
            .as_ref()
            .map(|s| s.as_str().to_string())
    }

            pub async fn successful_password_async(&self) -> Option<String> {
        self.successful_password
            .lock()
            .await
            .as_ref()
            .map(|s| s.as_str().to_string())
    }

                    pub async fn shell_run(
        &self,
        command: &str,
        timeout: Option<Duration>,
    ) -> Result<crate::shell::ShellRunResult, SshError> {
        self.shell.run(command, timeout).await
    }

                pub async fn scp_upload(
        &self,
        local: &std::path::Path,
        remote: &str,
        preserve: bool,
    ) -> Result<(), SshError> {
        let _permit = self.acquire_permit().await?;
        crate::scp::ScpTransfer::new(&self.shared)
            .upload(local, remote, preserve)
            .await
    }

            pub async fn scp_download(
        &self,
        remote: &str,
        local: &std::path::Path,
        preserve: bool,
    ) -> Result<std::path::PathBuf, SshError> {
        let _permit = self.acquire_permit().await?;
        crate::scp::ScpTransfer::new(&self.shared)
            .download(remote, local, preserve)
            .await
    }

                pub async fn connect(&self) -> Result<String, SshError> {
        let _serial = self.connect_lock.lock().await;
        if self.is_connected() {
            return Ok(self
                .successful_password
                .lock()
                .await
                .as_ref()
                .map(|s| s.as_str().to_string())
                .unwrap_or_default());
        }
        self.shared.disconnected.store(false, Ordering::SeqCst);

                                        let mut preferred = russh::Preferred::default();
        preferred.key.to_mut().push(russh::keys::key::SSH_RSA);
        let config = Arc::new(client::Config {
            inactivity_timeout: Some(Duration::from_secs(600)),
            keepalive_interval: self.keepalive_interval,
            keepalive_max: self.keepalive_max,
            preferred,
            ..client::Config::default()
        });
        let handler = TofuHandler {
            known_hosts: KnownHosts::new(self.known_hosts.path().to_path_buf()),
            host: self.host.clone(),
            port: self.port,
            gate: self.gate.clone(),
            shared: self.shared.clone(),
        };

        let connect_fut = client::connect(config, (self.host.as_str(), self.port), handler);
        let timeout = if self.known_hosts.has_entry(&self.host, self.port) {
            self.connect_timeout
        } else {
            Duration::from_secs(600)
        };
        let mut handle = match tokio::time::timeout(timeout, connect_fut).await {
            Ok(Ok(handle)) => handle,
            Ok(Err(russh::Error::UnknownKey)) => {
                return Err(SshError::HostKeyMismatch {
                    host: self.host.clone(),
                })
            }
            Ok(Err(err)) => return Err(err.into()),
            Err(_elapsed) => {
                return Err(SshError::ConnectTimeout {
                    host: self.host.clone(),
                })
            }
        };

        let mut attempts = 0;
        let passwords = self.passwords.lock().await.clone();
        for (index, password) in passwords.iter().enumerate() {
            if index > 0 {
                tokio::time::sleep(self.auth_pause).await;
            }
            attempts += 1;
            if handle
                .authenticate_password(&self.login, password.as_str())
                .await?
            {
                let password = password.as_str().to_string();
                *self.successful_password.lock().await = Some(Zeroizing::new(password.clone()));
                *self.shared.handle.lock().await = Some(Arc::new(handle));
                self.shared.has_handle.store(true, Ordering::SeqCst);
                return Ok(password);
            }
        }
        Err(SshError::AuthFailed { attempts })
    }

                        pub async fn exec(
        &self,
        command: &str,
        timeout: Option<Duration>,
    ) -> Result<ExecResult, SshError> {
        let _permit = self.acquire_permit().await?;
        let mut channel = self.open_channel().await?;
        channel.exec(true, command).await?;

        let deadline = tokio::time::Instant::now() + timeout.unwrap_or(self.exec_timeout);
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut exit_code: Option<i32> = None;

        loop {
            let msg = tokio::select! {
                _ = self.shared.token.cancelled() => {
                    let _ = channel.close().await;
                    return Err(SshError::Disconnected("сессия прервана".into()));
                }
                _ = tokio::time::sleep_until(deadline) => {
                    let _ = channel.close().await;
                    return Err(SshError::CommandTimeout);
                }
                m = channel.wait() => m,
            };
            match msg {
                Some(ChannelMsg::Data { ref data }) => stdout.extend_from_slice(data),
                Some(ChannelMsg::ExtendedData { ref data, .. }) => stderr.extend_from_slice(data),
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    exit_code = Some(exit_status as i32)
                }
                                                Some(ChannelMsg::Eof) => continue,
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            }
        }
        Ok(ExecResult {
            exit_code: exit_code.unwrap_or(-1),
            stdout,
            stderr,
        })
    }

                        pub fn execute_streaming(&self, command: &str, timeout: Option<Duration>) -> u64 {
        let id = self.next_command_id();
        let shared = self.shared.clone();
        let channel_limit = self.channel_limit.clone();
        let command = command.to_string();
        let default_timeout = self.exec_timeout;
        let host = self.host.clone();
        let port = self.port;
        let known_hosts = KnownHosts::new(self.known_hosts.path().to_path_buf());
        tokio::spawn(async move {
            let result = run_streaming(
                &shared,
                &channel_limit,
                &id,
                &command,
                timeout,
                default_timeout,
            )
            .await;
            let terminal = match result {
                Ok((exit_code, stderr)) => SshEvent::StreamEnd {
                    id,
                    exit_code,
                    stderr,
                },
                Err(SshError::CommandTimeout) => SshEvent::StreamEnd {
                    id,
                    exit_code: -1,
                    stderr: "таймаут выполнения команды".into(),
                },
                Err(SshError::Disconnected(reason)) => SshEvent::StreamEnd {
                    id,
                    exit_code: -1,
                    stderr: reason,
                },
                Err(err) => SshEvent::StreamEnd {
                    id,
                    exit_code: -1,
                    stderr: err.to_string(),
                },
            };
            let _ = (&host, &port, &known_hosts);
            shared.events.send(terminal).await;
        });
        id
    }

    async fn acquire_permit(&self) -> Result<tokio::sync::OwnedSemaphorePermit, SshError> {
        let token = self.shared.token.clone();
        tokio::select! {
            _ = token.cancelled() => {
                Err(SshError::Disconnected("сессия прервана".into()))
            }
            permit = self.channel_limit.clone().acquire_owned() => {
                permit.map_err(|_| SshError::Disconnected("пул каналов закрыт".into()))
            }
        }
    }

    async fn open_channel(&self) -> Result<russh::Channel<client::Msg>, SshError> {
        let handle = self
            .shared
            .handle
            .lock()
            .await
            .as_ref()
            .ok_or_else(|| SshError::Disconnected("нет соединения".into()))?
            .clone();
        Ok(handle.channel_open_session().await?)
    }

    /// Прямой TCP-канал (direct-tcpip) для SSH-туннелей.
    /// Возвращает Channel; данные качаются через `channel.into_stream()`.
    pub async fn open_direct_tcpip(
        &self,
        host_to_connect: &str,
        port_to_connect: u16,
        originator_ip: &str,
        originator_port: u16,
    ) -> Result<russh::Channel<client::Msg>, SshError> {
        let _permit = self.acquire_permit().await?;
        let handle = self
            .shared
            .handle
            .lock()
            .await
            .as_ref()
            .ok_or_else(|| SshError::Disconnected("нет соединения".into()))?
            .clone();
        let token = self.shared.token.clone();
        let opened = tokio::select! {
            _ = token.cancelled() => Err(SshError::Disconnected("сессия прервана".into())),
            ch = handle.channel_open_direct_tcpip(
                host_to_connect.to_string(),
                port_to_connect as u32,
                originator_ip.to_string(),
                originator_port as u32,
            ) => ch.map_err(SshError::from),
        }?;
        Ok(opened)
    }

            pub async fn pty_open(
        &self,
        cols: u32,
        rows: u32,
        term: &str,
    ) -> Result<Arc<PtySession>, PtyError> {
        if !self.is_connected() {
            return Err(PtyError::NotConnected);
        }
        open_pty(&self.shared, cols, rows, term).await
    }

                        pub async fn sftp_open(&self) -> Result<Arc<crate::sftp::KernelSftp>, crate::sftp::SftpError> {
        use crate::sftp::{KernelSftp, SftpError};
        if !self.is_connected() {
            return Err(SftpError::NotConnected);
        }
        self.shared.sftp_slots.open()?;
        match self.open_sftp_channel().await {
            Ok(ops) => {
                let mut kernel = KernelSftp::new(Arc::new(ops));
                let slots = self.shared.sftp_slots.clone_handle();
                kernel.set_on_close(Box::new(move || slots.close_active("sftp закрыт")));
                Ok(Arc::new(kernel))
            }
            Err(err) => {
                self.shared.sftp_slots.close_active("sftp open failed");
                Err(err)
            }
        }
    }

    async fn open_sftp_channel(&self) -> Result<crate::sftp::RawOps, crate::sftp::SftpError> {
        use crate::sftp::{RawOps, SftpError};
        use russh::ChannelMsg;
        let mut channel = self
            .open_channel()
            .await
            .map_err(|_| SftpError::NotConnected)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|_| SftpError::NoSubsystem)?;
                                loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::Failure) => return Err(SftpError::NoSubsystem),
                Some(ChannelMsg::WindowAdjusted { .. }) => continue,
                _ => return Err(SftpError::NoSubsystem),
            }
        }
        let raw = RawSftpSession::new(channel.into_stream());
                raw.set_timeout(10);
        raw.init().await.map_err(|err| {
            if matches!(err, russh_sftp::client::error::Error::Timeout) {
                SftpError::Timeout
            } else {
                SftpError::from_raw(err)
            }
        })?;
        Ok(RawOps { raw })
    }

        pub async fn disconnect(&self) {
        self.shared
            .pty_slots
            .close_active("сессия закрыта приложением");
        self.shared
            .sftp_slots
            .close_active("сессия закрыта приложением");
        let handle = self.shared.handle.lock().await.take();
        self.shared.has_handle.store(false, Ordering::SeqCst);
        if let Some(handle) = handle {
            let _ = handle
                .disconnect(Disconnect::ByApplication, "", "english")
                .await;
        }
    }

                pub fn abort(&self) {
        self.shared.token.cancel();
        self.shared.pty_slots.close_active("сессия прервана");
        self.shared.sftp_slots.close_active("сессия прервана");
        self.shared.has_handle.store(false, Ordering::SeqCst);
        self.shared.disconnected.store(true, Ordering::SeqCst);
        if let Ok(mut slot) = self.successful_password.try_lock() {
            *slot = None;
        }
        let handle = self.shared.handle.blocking_lock().take();
        if let Some(handle) = handle {
                                    match tokio::runtime::Handle::try_current() {
                Ok(runtime) => {
                    runtime.spawn(async move {
                        let _ = handle
                            .disconnect(Disconnect::ByApplication, "", "english")
                            .await;
                    });
                }
                Err(_) => {
                    drop(handle);
                }
            }
        }
    }
}

async fn run_streaming(
    shared: &Arc<Shared>,
    channel_limit: &Arc<Semaphore>,
    id: &u64,
    command: &str,
    timeout: Option<Duration>,
    default_timeout: Duration,
) -> Result<(i32, String), SshError> {
    let token = shared.token.clone();
    let _permit = tokio::select! {
        _ = token.cancelled() => {
            return Err(SshError::Disconnected("сессия прервана".into()));
        }
        permit = channel_limit.clone().acquire_owned() => {
            permit.map_err(|_| SshError::Disconnected("пул каналов закрыт".into()))?
        }
    };
    let handle = shared
        .handle
        .lock()
        .await
        .as_ref()
        .ok_or_else(|| SshError::Disconnected("нет соединения".into()))?
        .clone();
    let mut channel = handle.channel_open_session().await?;
    channel.exec(true, command).await?;

    let deadline = tokio::time::Instant::now() + timeout.unwrap_or(default_timeout);
    let mut decoder = LineDecoder::default();
    let mut stderr = Vec::new();
    let mut exit_code: Option<i32> = None;

    loop {
        let msg = tokio::select! {
            _ = token.cancelled() => {
                let _ = channel.close().await;
                let tail = decoder.flush().unwrap_or_default();
                if !tail.is_empty() {
                    shared.events.send(SshEvent::StreamLine { id: *id, line: tail }).await;
                }
                return Err(SshError::Disconnected("сессия прервана".into()));
            }
            _ = tokio::time::sleep_until(deadline) => {
                let _ = channel.close().await;
                return Err(SshError::CommandTimeout);
            }
            m = channel.wait() => m,
        };
        match msg {
            Some(ChannelMsg::Data { ref data }) => {
                for line in decoder.push(data) {
                    shared
                        .events
                        .send(SshEvent::StreamLine { id: *id, line })
                        .await;
                }
            }
            Some(ChannelMsg::ExtendedData { ref data, .. }) => stderr.extend_from_slice(data),
            Some(ChannelMsg::ExitStatus { exit_status }) => exit_code = Some(exit_status as i32),
            Some(ChannelMsg::Eof) => continue,
            Some(ChannelMsg::Close) | None => break,
            Some(_) => {}
        }
    }
    if let Some(tail) = decoder.flush() {
        shared
            .events
            .send(SshEvent::StreamLine {
                id: *id,
                line: tail,
            })
            .await;
    }
    Ok((exit_code.unwrap_or(-1), ExecResult::decode(&stderr)))
}

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    const RSA_KEY: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgwCy4oQ7fTCp5GpKTPTD/epy0hpXrFxV2ThjITi7oOblxNst24oP+2TSNNU68u7/4LwHGS+p+Dze/Uvuym3gGrCMNrAOLv7Y4d81ydmf0UB9At6DARnaXg+40U9OF66O/ky0y4X1hKZzuV8iBFzhXY3EI+o577P5YqAlrzlw6ovun7xv";
    const ED_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPK8Vt4zGz3gxHFcWE3qekb2qcWmxztxbn4WhJ501UNo";

    #[test]
    fn winscp_format_rsa_1040() {
        assert_eq!(
            winscp_fingerprint_of_openssh(RSA_KEY),
            "ssh-rsa 1040 BqRaB2raZLJOGlchOe1HJ945JfeUOQ4o3ir9TUno8K0"
        );
    }

    #[test]
    fn winscp_format_ed25519() {
        assert_eq!(
            winscp_fingerprint_of_openssh(ED_KEY),
            "ssh-ed25519 256 YRAz1QwP0ywAAooL4uCaTs0E+D6db5Ip7n7CiWIrqDA"
        );
    }

    #[test]
    fn openssh_format_keeps_prefix() {
        assert_eq!(
            fingerprint_of_openssh(ED_KEY),
            "SHA256:YRAz1QwP0ywAAooL4uCaTs0E+D6db5Ip7n7CiWIrqDA"
        );
    }
}
