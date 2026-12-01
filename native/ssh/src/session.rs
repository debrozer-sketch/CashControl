//! SSH-транспорт на russh: один handshake первого контакта (TOFU без
//! второго подключения — дефект 3.x), перебор паролей, exec и
//! стриминг.
//!
//! Аудит прототипа учтён: abort закрывает транспорт при живых
//! инфлайт-командах (CancellationToken), is_connected честный (флаг из
//! колбэка disconnected), лимит каналов и таймауты — параметры,
//! terminate на таймауте, пауза между паролями.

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

/// Строка ключа сервера: `<алгоритм> <base64>` — формат known_hosts.
fn key_openssh(key: &PublicKey) -> String {
    format!("{} {}", key.name(), key.public_key_base64())
}

/// Битность ключа для диалога TOFU (best effort).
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

/// Результат команды. Кодировка: utf-8, при сбое — cp1251 (реалии
/// касс 3.x: не-UTF8 вывод старых образов).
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

/// Построчный декодер стриминга: держит межчанковый хвост (utf-8
/// мультибайт может рваться по границам чанков — фикс терминала 3.x).
#[derive(Default)]
pub struct LineDecoder {
    tail: Vec<u8>,
}

impl LineDecoder {
    /// Дописать чанк, вернуть завершённые строки (без \n и \r).
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.tail.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(pos) = self.tail.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = self.tail.drain(..=pos).collect();
            line.pop(); // \n
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            lines.push(ExecResult::decode(&line));
        }
        lines
    }

    /// Незавершённый хвост (после Close — декодировать как есть).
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

/// Решение Python-стороны по ключу хоста (диалог TOFU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateVerdict {
    /// Принять ключ (и записать для FirstUse).
    Accept,
    /// Отказать в подключении.
    Reject,
    /// Ключ изменился: забыть старый, записать новый.
    ForgetAndAccept,
}

/// Врата решения по ключу хоста. Реализация моста ждёт решения
/// пользователя (диалог Qt); в тестах — автодоверие.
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

/// Только уже записанные ключи: первый контакт и смена — отказ.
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

/// Автодоверие: первый контакт записывается без вопросов, смена
/// ключа — отказ. Для юнит/интеграционных тестов ядра.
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

/// События сессии — общий канал для моста (poll-модель).
#[derive(Debug, Clone)]
pub enum SshEvent {
    /// Запрос решения по ключу хоста (handshake ждёт вердикта).
    HostKey {
        decision: HostKeyDecision,
        expected_fingerprint: Option<String>,
        algorithm: String,
        bits: u32,
        actual_fingerprint: String,
    },
    /// Строка stdout стриминга.
    StreamLine { id: u64, line: String },
    /// Терминальное событие стриминга (паритет _3: exit_code/stderr
    /// читаются после потока строк — collect.py).
    StreamEnd {
        id: u64,
        exit_code: i32,
        stderr: String,
    },
    /// Транспорт умер (сервер, сеть).
    Disconnected { reason: String },
}

/// Шина событий: отправка блокирующая (backpressure) — при заполнении
/// канала ядро ждёт, не дропает (решение builder check).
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

/// Общее состояние транспорта: токен отмены, handle, флаги.
pub(crate) struct Shared {
    pub(crate) token: CancellationToken,
    pub(crate) handle: Mutex<Option<Arc<Handle<TofuHandler>>>>,
    /// has_handle/disconnected — без блокировок: is_connected зовётся
    /// и из async, и из sync-контекста моста.
    has_handle: AtomicBool,
    disconnected: AtomicBool,
    events: EventBus,
    /// Разовый слот pty: один терминал на соединение, МИМО
    /// channel_limit (живой терминал не съедает канал кассы).
    pub(crate) pty_slots: crate::pty::PtySlots,
    /// Разовый слот SFTP: одна сессия на соединение, МИМО
    /// channel_limit (ревизия 3в).
    pub(crate) sftp_slots: crate::sftp::SftpSlots,
}

/// Обработчик TOFU внутри handshake — второе подключение не нужно
/// (дефект 3.x устранён самой моделью russh).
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
        // Пользователь должен увидеть запрос до продолжения handshake:
        // событие в канал, ожидание решения в вратах (мост: oneshot).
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
        // Разрыв транспорта гасит все pty: читатели увидят закрытие
        // канала, но честная причина — отсюда.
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

/// Отпечаток из openssh-строки ключа: SHA256:base64-nopad хеша блоба
/// (формат диалога _3).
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

/// Отпечаток в формате WinSCP: `<алгоритм> <бит> <base64-sha256-без-префикса>`.
/// Эта версия WinSCP не принимает `SHA256:...` без типа ключа и размера
/// (сравнение строковое: её собственный отпечаток печатается без префикса).
/// Биты — длина mpint модуля в байтах * 8 (как у ssh-keygen и WinSCP).
/// Если разобрать блоб не удалось — отдаём новый формат `SHA256:...`
/// (современные сборки WinSCP понимают его).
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
            // mpint может нести ведущий 0x00 (старший бит) — как ssh-keygen и
            // WinSCP, считаем биты по значимым байтам модуля.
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

/// base64 стандартный (с паддингом) — узкий помощник без зависимости.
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

pub struct SshSession {
    host: String,
    port: u16,
    login: String,
    passwords: Mutex<Vec<Zeroizing<String>>>,
    successful_password: Mutex<Option<Zeroizing<String>>>,
    known_hosts: KnownHosts,
    gate: Arc<dyn HostKeyGate>,
    shared: Arc<Shared>,
    /// Лимит параллельных каналов — от ChannelOpenError на TinyCore.
    channel_limit: Arc<Semaphore>,
    connect_timeout: Duration,
    exec_timeout: Duration,
    /// Сериализация connect — паритет `_connect_lock` из _3.
    connect_lock: Arc<Mutex<()>>,
    /// Persist-shell для FM (кусочек 8): команды через один канал.
    shell: crate::shell::ShellSession,
    next_id: AtomicU64,
    /// Пауза между попытками пароля (риск fail2ban на Ubuntu).
    auth_pause: Duration,
    keepalive_interval: Option<Duration>,
    keepalive_max: usize,
}

impl SshSession {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        host: impl Into<String>,
        port: u16,
        login: impl Into<String>,
        passwords: Vec<String>,
        known_hosts_path: impl Into<std::path::PathBuf>,
        gate: Arc<dyn HostKeyGate>,
        events: EventBus,
        connect_timeout: Duration,
        exec_timeout: Duration,
        channel_limit: usize,
        keepalive_interval: Option<Duration>,
        keepalive_max: usize,
        auth_pause: Duration,
    ) -> Self {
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
            host: host.into(),
            port,
            login: login.into(),
            passwords: Mutex::new(passwords.into_iter().map(Zeroizing::new).collect()),
            successful_password: Mutex::new(None),
            known_hosts: KnownHosts::new(known_hosts_path),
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

    /// Список паролей для перебора — мост получает его от
    /// PasswordManager в момент connect (ядру заранее не нужен).
    pub fn set_passwords(&self, passwords: Vec<String>) {
        *self.passwords.blocking_lock() = passwords.into_iter().map(Zeroizing::new).collect();
    }

    /// Забыть ключ этого хоста — действие пользователя из диалога
    /// «ключ изменился».
    pub fn known_hosts_forget(&self) -> std::io::Result<usize> {
        self.known_hosts.forget(&self.host, self.port)
    }

    pub fn next_command_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

    /// Честный статус: handle установлен И транспорт жив (флаг из
    /// колбэка disconnected — russh 0.46 не даёт запроса состояния).
    pub fn is_connected(&self) -> bool {
        self.shared.has_handle.load(Ordering::SeqCst)
            && !self.shared.disconnected.load(Ordering::SeqCst)
    }

    /// Пароль, на котором удалось войти (для PasswordManager.cache_success).
    /// Сбрасывается при abort — паритет _3 (читают toolbar/drop_upload).
    pub fn successful_password(&self) -> Option<String> {
        self.successful_password
            .blocking_lock()
            .as_ref()
            .map(|s| s.as_str().to_string())
    }

    /// Async-вариант: безопасно читать использованный пароль из async-кода
    /// без blocking_lock (нельзя звать внутри tokio-контекста).
    pub async fn successful_password_async(&self) -> Option<String> {
        self.successful_password
            .lock()
            .await
            .as_ref()
            .map(|s| s.as_str().to_string())
    }

    /// Команда через persist-shell (кусочек 8): один канал `shell`,
    /// маркерная рамка, stderr слит в stdout. Обход каприза dropbear
    /// «перестаёт открывать каналы после нескольких exec». Сериализовано
    /// внутренним мьютексом ShellSession.
    pub async fn shell_run(
        &self,
        command: &str,
        timeout: Option<Duration>,
    ) -> Result<crate::shell::ShellRunResult, SshError> {
        self.shell.run(command, timeout).await
    }

    /// SCP-загрузка на кассу (кусочек 8): протокол SCP-1, канал
    /// `scp -t <path>`. Параллельные переносы одной сессии
    /// сериализует вызывающий (transfer_section на Python-стороне).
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

    /// SCP-скачивание с кассы: канал `scp -f <path>`, возвращает
    /// локальный путь результата (имя сервера при local-каталоге).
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

    /// Подключение: handshake с TOFU, перебор паролей. Возвращает
    /// пароль, на котором вошли. Сериализовано (второй connect ждёт
    /// первый — паритет _connect_lock _3).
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

        // Старые dropbear (TinyCore-касса 2019.78) предлагают только
        // ssh-rsa (SHA1) и ssh-dss: без SSH_RSA в списке хост-ключей
        // handshake падает «no common algorithm». В конец списка —
        // сильные алгоритмы остаются в приоритете.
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

    /// Команда на текущем соединении (без реконнекта — волны
    /// коллекторов). Таймаут None — дефолт сессии (анти-B10: None с
    /// Python-стороны в ядро не прокидывается). На таймауте канал
    /// закрывается — сервер прибивает процесс (паритет
    /// process.terminate() из _3, анти-B5).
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
                // Eof не выходит: сервер может слать хвосты вывода после
                // статуса — выходим только по Close (приёмка прототипа).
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

    /// Стриминг: строки stdout идут событиями StreamLine (backpressure:
    /// канал событий заполнен — ядро ждёт), терминал — StreamEnd с
    /// exit_code/stderr (паритет _3: collect.py читает результат после
    /// потока). Возвращает id команды. Таймаут/аборт — terminate +
    /// StreamEnd с exit_code -1.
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

    /// Открыть интерактивный PTY (терминал): МИМО channel_limit,
    /// лимит 1 pty на соединение (повторный — PtyError::AlreadyOpen).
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

    /// Открыть SFTP-сессию: МИМО channel_limit, лимит 1 на соединение.
    /// Подсистема запрашивается с want_reply=true: отказ dropbear
    /// (нет sftp-subsystem) читается как ChannelMsg::Failure до
    /// передачи канала в russh-sftp — мгновенный NoSubsystem вместо
    /// таймаута init.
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
        // Ответ на subsystem: Success или Failure (dropbear). russh по
        // пути доставляет служебные WindowAdjusted — пропускаем до
        // содержательного ответа.
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::Failure) => return Err(SftpError::NoSubsystem),
                Some(ChannelMsg::WindowAdjusted { .. }) => continue,
                _ => return Err(SftpError::NoSubsystem),
            }
        }
        let raw = RawSftpSession::new(channel.into_stream());
        // init — первый RPC; таймаут паритет SFTP_SUBSYSTEM_TIMEOUT.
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

    /// Мягкое закрытие: Disconnect::ByApplication и освобождение.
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

    /// Резкий обрыв из синхронного кода (GUI, closeEvent): все
    /// инфлайт-команды выходят по токену, транспорт рвётся, пароль
    /// сбрасывается — паритет _3 (`conn.abort()`).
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
            // Отправка Disconnect — если рантайм доступен, фоново;
            // иначе Handle дропается сразу (транспорт закрывается).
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

/// Тело стриминга: цикл чтения с событиями строк, общий deadline,
/// terminate по таймауту.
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