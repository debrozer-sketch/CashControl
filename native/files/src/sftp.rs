
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use cc_ssh::sftp::{KernelSftp, SftpEntry as KEntry, SftpError as KernelError};
use cc_ssh::{EventBus, GateVerdict, HostKeyDecision, HostKeyGate, SshConfig, SshSession};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::Mutex;

use crate::path;
use crate::vfs::*;

const CHUNK: usize = 256 * 1024;

#[derive(Clone, Debug)]
pub struct HostKeyQuestion {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
        pub changed_from: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptAnswer {
        Trust,
        TrustOnce,
    Reject,
}

pub type PromptFn = Arc<dyn Fn(HostKeyQuestion) -> PromptAnswer + Send + Sync>;

struct GateBridge {
    prompt: PromptFn,
    host: String,
    port: u16,
    rejected: Arc<AtomicBool>,
            once: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl HostKeyGate for GateBridge {
    async fn decide(
        &self,
        decision: HostKeyDecision,
        expected: Option<String>,
        algorithm: String,
        _bits: u32,
        fingerprint: String,
    ) -> GateVerdict {
        match decision {
            HostKeyDecision::Trusted => GateVerdict::Accept,
            HostKeyDecision::FirstUse => GateVerdict::Accept,
            HostKeyDecision::Mismatch => {
                let once = decision == HostKeyDecision::FirstUse;
                let q = HostKeyQuestion {
                    host: self.host.clone(),
                    port: self.port,
                    algorithm,
                    fingerprint,
                    changed_from: if decision == HostKeyDecision::Mismatch {
                        expected
                    } else {
                        None
                    },
                };
                let prompt = self.prompt.clone();
                let answer = tokio::task::spawn_blocking(move || prompt(q))
                    .await
                    .unwrap_or(PromptAnswer::Reject);
                match answer {
                    PromptAnswer::Trust => GateVerdict::Accept,
                    PromptAnswer::TrustOnce => {
                        if once {
                            self.once.store(true, Ordering::SeqCst);
                        }
                        GateVerdict::Accept
                    }
                    PromptAnswer::Reject => {
                        self.rejected.store(true, Ordering::SeqCst);
                        GateVerdict::Reject
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct SftpConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub label: String,
    pub connect_timeout: Duration,
    pub op_timeout: Duration,
}

impl SftpConfig {
    pub fn new(host: &str, port: u16, user: &str) -> Self {
        SftpConfig {
            host: host.into(),
            port,
            user: user.into(),
            label: format!("{user}@{host}"),
            connect_timeout: Duration::from_secs(10),
            op_timeout: Duration::from_secs(60),
        }
    }
}

struct Link {
    session: Arc<SshSession>,
            kernel: Option<Arc<KernelSftp>>,
}

pub struct SftpFs {
    cfg: SftpConfig,
    known_hosts: PathBuf,
    prompt: PromptFn,
        password: std::sync::Mutex<Option<zeroize::Zeroizing<String>>>,
    link: Mutex<Option<Link>>,
    alive: AtomicBool,
}

impl SftpFs {
    pub fn new(cfg: SftpConfig, known_hosts: PathBuf, prompt: PromptFn) -> Arc<Self> {
        Arc::new(SftpFs {
            cfg,
            known_hosts,
            prompt,
            password: std::sync::Mutex::new(None),
            link: Mutex::new(None),
            alive: AtomicBool::new(false),
        })
    }

            pub async fn connect(&self, password: &str) -> FsResult<()> {
        *self.password.lock().unwrap() = Some(zeroize::Zeroizing::new(password.to_string()));
        let mut g = self.link.lock().await;
        *g = Some(self.dial().await?);
        self.alive.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn dial(&self) -> FsResult<Link> {
        let c = &self.cfg;
        let password = self.password.lock().unwrap().clone();
        let rejected = Arc::new(AtomicBool::new(false));
        let once = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(GateBridge {
            prompt: self.prompt.clone(),
            host: c.host.clone(),
            port: c.port,
            rejected: rejected.clone(),
            once: once.clone(),
        });
        let (events, mut rx) = EventBus::new(16);
        let session = Arc::new(SshSession::new(
            SshConfig::host(c.host.clone())
                .port(c.port)
                .login(c.user.clone())
                .passwords(password.as_ref().map(|p| vec![p.to_string()]).unwrap_or_default())
                .known_hosts(self.known_hosts.clone())
                .connect_timeout(c.connect_timeout)
                .exec_timeout(c.op_timeout)
                .channel_limit(4)
                .keepalive(Some(Duration::from_secs(20)), 3),
            gate,
            events,
        ));
                        let alive = Arc::new(AtomicBool::new(false));
        let alive2 = alive.clone();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                if matches!(ev, cc_ssh::SshEvent::Disconnected { .. }) {
                    alive2.store(false, Ordering::SeqCst);
                }
            }
        });
        if let Err(e) = session.connect().await {
            if rejected.load(Ordering::SeqCst) {
                return Err(FsError::new(
                    ErrKind::Permission,
                    "Ключ сервера отклонён пользователем",
                ));
            }
            return Err(match e {
                cc_ssh::SshError::AuthFailed { .. } => FsError::new(
                    ErrKind::Permission,
                    format!("Сервер {} отклонил вход ({})", c.host, c.user),
                ),
                other => FsError::new(
                    ErrKind::Disconnected,
                    format!("Нет соединения с {}:{}: {other}", c.host, c.port),
                ),
            });
        }
        let kernel = match session.sftp_open().await {
            Ok(k) => Some(k),
            Err(sftp_err) => {
                                let check = session.exec("pwd", Some(c.op_timeout)).await;
                if check.is_err() {
                    return Err(FsError::new(
                        ErrKind::Disconnected,
                        format!("Ни SFTP ({sftp_err}), ни shell недоступны"),
                    ));
                }
                None
            }
        };
        if once.load(Ordering::SeqCst) {
            let _ = session.known_hosts_forget();
        }
        alive.store(true, Ordering::SeqCst);
        Ok(Link { session, kernel })
    }

            async fn link(&self) -> FsResult<(Arc<SshSession>, Option<Arc<KernelSftp>>)> {
        let mut g = self.link.lock().await;
        let dead = match g.as_ref() {
            Some(l) => !self.alive.load(Ordering::SeqCst) || !l.session.is_connected(),
            None => true,
        };
        if dead {
            self.alive.store(false, Ordering::SeqCst);
            *g = Some(self.dial().await?);
            self.alive.store(true, Ordering::SeqCst);
        }
        let l = g.as_ref().expect("link установлен");
        Ok((l.session.clone(), l.kernel.clone()))
    }

        async fn with_retry<T, F, Fut>(&self, f: F) -> FsResult<T>
    where
        F: Fn(Arc<KernelSftp>) -> Fut,
        Fut: Future<Output = Result<T, KernelError>>,
    {
        for attempt in 0..2 {
            let (_, kernel) = self.link().await?;
            let k = match kernel {
                Some(k) => k,
                None => {
                    return Err(FsError::new(
                        ErrKind::Other,
                        "SFTP недоступен на этом сервере",
                    ))
                }
            };
            match f(k).await {
                Ok(v) => return Ok(v),
                Err(e) => {
                    let me = map_kernel(&e);
                    if me.kind == ErrKind::Disconnected && attempt == 0 {
                        *self.link.lock().await = None;
                        self.alive.store(false, Ordering::SeqCst);
                        continue;
                    }
                    return Err(me);
                }
            }
        }
        unreachable!()
    }
}

fn map_kernel(e: &KernelError) -> FsError {
    match e {
        KernelError::NotFound => FsError::new(ErrKind::NotFound, "не найден"),
        KernelError::PermissionDenied => FsError::new(ErrKind::Permission, "нет доступа"),
        KernelError::Cancelled => FsError::cancelled(),
        KernelError::Timeout | KernelError::NotConnected | KernelError::NoSubsystem => {
            FsError::new(ErrKind::Disconnected, format!("{e}"))
        }
        KernelError::AlreadyOpen => FsError::new(
            ErrKind::Other,
            "SFTP-сессия уже открыта для этого соединения",
        ),
        KernelError::Protocol(m) if is_disconnect_text(m) => {
            FsError::new(ErrKind::Disconnected, "Соединение с сервером потеряно")
        }
        KernelError::Io(m) if is_disconnect_text(&m.to_string()) => {
            FsError::new(ErrKind::Disconnected, "Соединение с сервером потеряно")
        }
        other => FsError::other(format!("{other}")),
    }
}

fn is_disconnect_text(m: &str) -> bool {
    let m = m.to_lowercase();
    m.contains("closed")
        || m.contains("broken")
        || m.contains("reset")
        || m.contains("not connected")
}


fn sh_quote(p: &str) -> String {
    format!("'{}'", p.replace('\'', r"'\''"))
}

async fn sh_exec(session: &SshSession, cmd: &str, timeout: Duration) -> FsResult<String> {
    let out = session
        .exec(cmd, Some(timeout))
        .await
        .map_err(|e| FsError::other(format!("SSH: {e}")))?;
    if out.exit_code != 0 {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(FsError::other(if err.is_empty() {
            format!("Код выхода {}", out.exit_code)
        } else {
            err
        }));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn rand_u64() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

fn parse_ls_line(line: &str) -> Option<Entry> {
    let line = line.trim_end();
    if line.is_empty() || line.starts_with("total ") {
        return None;
    }
    let first = line.chars().next()?;
    if !matches!(first, '-' | 'd' | 'l' | 'c' | 'b' | 'p' | 's') {
        return None;
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 9 {
        return None;
    }
    let size = parts[4].parse::<u64>().unwrap_or(0);
    let raw_name = parts[8..].join(" ");
    let name = if first == 'l' {
        raw_name.split(" -> ").next().unwrap_or(&raw_name).to_string()
    } else {
        raw_name
    };
    if name == "." || name == ".." || name.is_empty() {
        return None;
    }
    Some(if first == 'd' {
        Entry::dir(&name, 0)
    } else {
        Entry::file(&name, size, 0)
    })
}

/// Кодированный вывод `stat -c '%f\t%s\t%Y\t%n'`: hex-режим, размер, mtime,
/// имя. Работает одинаково на GNU coreutils и BusyBox (у касс). Имя —
/// последний, \t-разделённый сегмент: пробелы в именах не ломают разбор.
fn parse_stat_list_line(line: &str) -> Option<Entry> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.is_empty() {
        return None;
    }
    let mut f = line.splitn(4, '\t');
    let mode = u32::from_str_radix(f.next()?.trim(), 16).ok()?;
    let size = f.next()?.trim().parse::<u64>().unwrap_or(0);
    let mtime = f.next()?.trim().parse::<i64>().unwrap_or(0);
    let raw_name = f.next()?.trim_start();
    if raw_name.is_empty() {
        return None;
    }
    // %N (GNU) печатает "link -> target", %n — голое имя. Гасим оба.
    let name = raw_name.split(" -> ").next().unwrap_or(raw_name);
    let name = name.rsplit('/').next().unwrap_or(name);
    if name == "." || name == ".." || name.is_empty() {
        return None;
    }
    const S_IFMT: u32 = 0o170000;
    const S_IFDIR: u32 = 0o040000;
    const S_IFLNK: u32 = 0o120000;
    let mut e = match mode & S_IFMT {
        S_IFDIR => Entry::dir(name, mtime),
        S_IFLNK => {
            let mut e = Entry::file(name, size, mtime);
            e.kind = EntryKind::Symlink;
            e
        }
        _ => Entry::file(name, size, mtime),
    };
    e.mode = Some(mode & 0o7777);
    Some(e)
}

/// Кодированный вывод `stat -c '%f\t%s\t%Y'` для одиночного узла.
fn parse_stat_simple_line(out: &str) -> Option<Entry> {
    let line = out.lines().next()?.trim_end_matches(['\r', '\n']);
    let mut f = line.splitn(3, '\t');
    let mode = u32::from_str_radix(f.next()?.trim(), 16).ok()?;
    let size = f.next()?.trim().parse::<u64>().unwrap_or(0);
    let mtime = f.next()?.trim().parse::<i64>().unwrap_or(0);
    const S_IFMT: u32 = 0o170000;
    const S_IFDIR: u32 = 0o040000;
    const S_IFLNK: u32 = 0o120000;
    let mut e = match mode & S_IFMT {
        S_IFDIR => Entry::dir("", mtime),
        S_IFLNK => {
            let mut e = Entry::file("", size, mtime);
            e.kind = EntryKind::Symlink;
            e
        }
        _ => Entry::file("", size, mtime),
    };
    e.mode = Some(mode & 0o7777);
    Some(e)
}

/// Shell-команды структурированного листинга: LC_ALL=C выключает локаль,
/// stat есть и в GNU coreutils, и в BusyBox. `2>/dev/null` + пустой вывод
/// при несработавшем glob → вызывающий уходит на ls-fallback.
fn stat_list_cmd(dir_quoted: &str) -> String {
    format!(
        "LC_ALL=C stat -c '%f\\t%s\\t%Y\\t%n' {d}/* {d}/.[!.]* 2>/dev/null",
        d = dir_quoted
    )
}

fn stat_one_cmd(path_quoted: &str) -> String {
    format!("LC_ALL=C stat -c '%f\\t%s\\t%Y' {p}", p = path_quoted)
}

struct ScpTempReader {
    file: tokio::fs::File,
    tmp: PathBuf,
}
impl Drop for ScpTempReader {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.tmp);
    }
}
impl AsyncRead for ScpTempReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.file).poll_read(cx, buf)
    }
}

struct ScpTempWriter {
    file: Option<tokio::fs::File>,
    tmp: PathBuf,
    remote: String,
    session: Arc<SshSession>,
    finish_fut: Option<Pin<Box<dyn Future<Output = std::io::Result<()>> + Send>>>,
}
impl Drop for ScpTempWriter {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.tmp);
    }
}
impl AsyncWrite for ScpTempWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.file.as_mut() {
            Some(f) => Pin::new(f).poll_write(cx, buf),
            None => Poll::Ready(Err(std::io::Error::other("Writer closed"))),
        }
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.file.as_mut() {
            Some(f) => Pin::new(f).poll_flush(cx),
            None => Poll::Ready(Ok(())),
        }
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if self.finish_fut.is_none() {
            let file = self.file.take();
            let tmp = self.tmp.clone();
            let remote = self.remote.clone();
            let session = self.session.clone();
            self.finish_fut = Some(Box::pin(async move {
                if let Some(mut f) = file {
                    use tokio::io::AsyncWriteExt;
                    f.flush().await?;
                    f.sync_all().await?;
                }
                session
                    .scp_upload(&tmp, &remote, false)
                    .await
                    .map_err(|e| std::io::Error::other(format!("SCP upload: {e}")))?;
                let _ = tokio::fs::remove_file(&tmp).await;
                Ok(())
            }));
        }
        if let Some(fut) = self.finish_fut.as_mut() {
            fut.as_mut().poll(cx)
        } else {
            Poll::Ready(Ok(()))
        }
    }
}

fn entry_from(
    name: String,
    size: Option<u64>,
    mtime: Option<u32>,
    perms: Option<u32>,
    is_dir: bool,
    is_symlink: bool,
) -> Entry {
    Entry {
        name,
        kind: if is_symlink {
            EntryKind::Symlink
        } else if is_dir {
            EntryKind::Dir
        } else {
            EntryKind::File
        },
        size: if is_dir { 0 } else { size.unwrap_or(0) },
        modified: mtime.map(|m| m as i64).unwrap_or(0),
        mode: perms.map(|p| p & 0o7777),
        owner: None,
        link_to_dir: false,
    }
}


type PendingRead = Pin<Box<dyn Future<Output = Result<Vec<u8>, KernelError>> + Send>>;
type PendingWrite = Pin<Box<dyn Future<Output = Result<(), KernelError>> + Send>>;

struct RemoteReader {
    kernel: Arc<KernelSftp>,
    handle: String,
    offset: u64,
        buf: Vec<u8>,
    pos: usize,
    pending: Option<PendingRead>,
}

impl RemoteReader {
    fn new(kernel: Arc<KernelSftp>, handle: String, offset: u64) -> Self {
        RemoteReader {
            kernel,
            handle,
            offset,
            buf: vec![],
            pos: 0,
            pending: None,
        }
    }
}

impl Drop for RemoteReader {
    fn drop(&mut self) {
        let kernel = self.kernel.clone();
        let handle = self.handle.clone();
                        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move {
                let _ = kernel.close_handle(&handle).await;
            });
        }
    }
}

impl AsyncRead for RemoteReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        loop {
            if this.pos < this.buf.len() {
                let n = (this.buf.len() - this.pos).min(out.remaining());
                out.put_slice(&this.buf[this.pos..this.pos + n]);
                this.pos += n;
                return Poll::Ready(Ok(()));
            }
            if let Some(f) = this.pending.as_mut() {
                match f.as_mut().poll(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Err(e)) => {
                        this.pending = None;
                        return Poll::Ready(Err(std::io::Error::other(format!("{e}"))));
                    }
                    Poll::Ready(Ok(chunk)) => {
                        this.pending = None;
                        if chunk.is_empty() {
                            return Poll::Ready(Ok(()));
                        }
                        this.offset += chunk.len() as u64;
                        this.buf = chunk;
                        this.pos = 0;
                        continue;
                    }
                }
            }
            let kernel = this.kernel.clone();
            let handle = this.handle.clone();
            let offset = this.offset;
            this.pending = Some(Box::pin(async move {
                kernel.read_chunk(&handle, offset, CHUNK as u32).await
            }));
        }
    }
}

struct RemoteWriter {
    kernel: Arc<KernelSftp>,
    handle: String,
    offset: u64,
    last_len: usize,
    pending: Option<PendingWrite>,
    closing: Option<PendingWrite>,
}

impl RemoteWriter {
    fn new(kernel: Arc<KernelSftp>, handle: String, offset: u64) -> Self {
        RemoteWriter {
            kernel,
            handle,
            offset,
            last_len: 0,
            pending: None,
            closing: None,
        }
    }
}

impl Drop for RemoteWriter {
    fn drop(&mut self) {
        let kernel = self.kernel.clone();
        let handle = self.handle.clone();
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move {
                let _ = kernel.close_handle(&handle).await;
            });
        }
    }
}

impl AsyncWrite for RemoteWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let this = &mut *self;
        loop {
            if let Some(f) = this.pending.as_mut() {
                match f.as_mut().poll(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Err(e)) => {
                        this.pending = None;
                        return Poll::Ready(Err(std::io::Error::other(format!("{e}"))));
                    }
                    Poll::Ready(Ok(())) => {
                        this.pending = None;
                        return Poll::Ready(Ok(this.last_len));
                    }
                }
            }
            let n = data.len().min(CHUNK);
            let kernel = this.kernel.clone();
            let handle = this.handle.clone();
            let offset = this.offset;
            let chunk = data[..n].to_vec();
            this.offset += n as u64;
            this.last_len = n;
            this.pending = Some(Box::pin(async move {
                kernel.write_chunk(&handle, offset, chunk).await
            }));
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        loop {
            if let Some(f) = this.closing.as_mut() {
                match f.as_mut().poll(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Err(e)) => {
                        this.closing = None;
                        return Poll::Ready(Err(std::io::Error::other(format!("{e}"))));
                    }
                    Poll::Ready(Ok(())) => {
                        this.closing = None;
                        return Poll::Ready(Ok(()));
                    }
                }
            }
            let kernel = this.kernel.clone();
            let handle = this.handle.clone();
            this.closing = Some(Box::pin(async move { kernel.close_handle(&handle).await }));
        }
    }
}

#[async_trait::async_trait]
impl FsSource for SftpFs {
    fn kind(&self) -> SourceKind {
        SourceKind::Sftp
    }
    fn id(&self) -> String {
        format!(
            "sftp://{}@{}:{}",
            self.cfg.user, self.cfg.host, self.cfg.port
        )
    }
    fn label(&self) -> String {
        self.cfg.label.clone()
    }
    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    async fn home(&self) -> FsResult<String> {
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            return sh_exec(&session, "pwd", self.cfg.op_timeout)
                .await
                .map(|s| s.trim().to_string());
        }
                Ok(self
            .with_retry(|k| async move { k.canonicalize(".").await })
            .await
            .unwrap_or_else(|_| "/".into()))
    }

    async fn list(&self, p: &str) -> FsResult<Vec<Entry>> {
        let np = path::normalize(p);
        let np_dir = np.clone();
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            // Структурированный вывод stat: без разбора человекочитаемых
            // дат, устойчив к пробелам в именах. Пустой вывод/ошибка
            // (нет stat, пустой каталог) → классический ls -la.
            if let Ok(out) = sh_exec(&session, &stat_list_cmd(&sh_quote(&np)), self.cfg.op_timeout).await {
                let entries: Vec<Entry> = out.lines().filter_map(parse_stat_list_line).collect();
                if !entries.is_empty() {
                    return Ok(entries);
                }
            }
            let out = sh_exec(
                &session,
                &format!("ls -la {}", sh_quote(&np)),
                self.cfg.op_timeout,
            )
            .await?;
            return Ok(out.lines().filter_map(parse_ls_line).collect());
        }
        let entries = self
            .with_retry(move |k| {
                let q = np_dir.clone();
                async move { k.list_dir(&q).await }
            })
            .await?;
        let mut out = vec![];
        for e in entries {
            let KEntry {
                name,
                size,
                mtime,
                permissions,
                is_dir,
                is_symlink,
            } = e;
            if name == "." || name == ".." {
                continue;
            }
            let mut entry = entry_from(name.clone(), size, mtime, permissions, is_dir, is_symlink);
            if entry.kind == EntryKind::Symlink {
                                                if let Ok(target) = self
                    .with_retry({
                        let full = path::join(&np, &name);
                        move |k| {
                            let full = full.clone();
                            async move { k.stat_follow(&full).await }
                        }
                    })
                    .await
                {
                    entry.link_to_dir = target.is_dir();
                    if !entry.link_to_dir {
                        entry.size = target.size.unwrap_or(0);
                    }
                }
            }
            out.push(entry);
        }
        Ok(out)
    }

    async fn stat(&self, p: &str) -> FsResult<Entry> {
        let np = path::normalize(p);
        let name = path::file_name(&np).unwrap_or_else(|| "/".into());
        let np_lstat = np.clone();
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            // stat (lstat по умолчанию и у GNU, и у BusyBox) не следует
            // симлинкам — паритет с kernel-путём; сбой → ls -ld fallback.
            if let Ok(out) = sh_exec(&session, &stat_one_cmd(&sh_quote(&np)), self.cfg.op_timeout).await {
                if let Some(mut e) = parse_stat_simple_line(&out) {
                    e.name = name;
                    return Ok(e);
                }
            }
            let out = sh_exec(
                &session,
                &format!("ls -ld {}", sh_quote(&np)),
                self.cfg.op_timeout,
            )
            .await?;
            let line = out.lines().next().unwrap_or("");
            let mut e = parse_ls_line(line)
                .ok_or_else(|| FsError::other("Не удалось разобрать вывод ls -ld"))?;
            e.name = name;
            return Ok(e);
        }
        let a = self
            .with_retry(move |k| {
                let q = np_lstat.clone();
                async move { k.stat(&q).await }
            })
            .await?;
        let mut e = entry_from(
            name,
            a.size,
            a.mtime,
            a.permissions,
            a.is_dir(),
            a.is_symlink(),
        );
        if e.kind == EntryKind::Symlink {
            if let Ok(t) = self
                .with_retry({
                    let np = np.clone();
                    move |k| {
                        let np = np.clone();
                        async move { k.stat_follow(&np).await }
                    }
                })
                .await
            {
                e.link_to_dir = t.is_dir();
                if !e.link_to_dir {
                    e.size = t.size.unwrap_or(0);
                }
            }
        }
        Ok(e)
    }

    async fn mkdir(&self, p: &str) -> FsResult<()> {
        let np = path::normalize(p);
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            return sh_exec(
                &session,
                &format!("mkdir -p {}", sh_quote(&np)),
                self.cfg.op_timeout,
            )
            .await
            .map(|_| ());
        }
        self.with_retry(move |k| {
            let q = np.clone();
            async move { k.mkdir(&q, None).await }
        })
        .await
    }

    async fn remove_file(&self, p: &str) -> FsResult<()> {
        let np = path::normalize(p);
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            return sh_exec(
                &session,
                &format!("rm -f {}", sh_quote(&np)),
                self.cfg.op_timeout,
            )
            .await
            .map(|_| ());
        }
        self.with_retry(move |k| {
            let q = np.clone();
            async move { k.remove(&q).await }
        })
        .await
    }

    async fn remove_dir(&self, p: &str) -> FsResult<()> {
        let np = path::normalize(p);
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            return sh_exec(
                &session,
                &format!("rmdir {}", sh_quote(&np)),
                self.cfg.op_timeout,
            )
            .await
            .map(|_| ());
        }
        self.with_retry(move |k| {
            let q = np.clone();
            async move { k.rmdir(&q).await }
        })
        .await
    }

    async fn rename(&self, from: &str, to: &str) -> FsResult<()> {
        let (a, b) = (path::normalize(from), path::normalize(to));
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            return sh_exec(
                &session,
                &format!("mv -f {} {}", sh_quote(&a), sh_quote(&b)),
                self.cfg.op_timeout,
            )
            .await
            .map(|_| ());
        }
                self.with_retry(move |k| {
            let (a, b) = (a.clone(), b.clone());
            async move { k.rename(&a, &b).await }
        })
        .await
    }

    async fn open_read(&self, p: &str, offset: u64) -> FsResult<Reader> {
        let np = path::normalize(p);
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            let tmp = std::env::temp_dir()
                .join(format!("cc_scp_r_{}_{}", std::process::id(), rand_u64()));
            session
                .scp_download(&np, &tmp, false)
                .await
                .map_err(|e| FsError::other(format!("SCP download: {e}")))?;
            let mut file =
                tokio::fs::File::open(&tmp).await.map_err(|e| FsError::other(e.to_string()))?;
            if offset > 0 {
                use tokio::io::AsyncSeekExt;
                file.seek(std::io::SeekFrom::Start(offset))
                    .await
                    .map_err(|e| FsError::other(e.to_string()))?;
            }
            return Ok(Box::pin(ScpTempReader { file, tmp }));
        }
        let handle = self
            .with_retry(move |k| {
                let q = np.clone();
                async move { k.open_read_handle(&q).await }
            })
            .await?;
        let (_, kernel) = self.link().await?;
        let kernel = kernel.expect("kernel установлен");
        Ok(Box::pin(RemoteReader::new(kernel, handle, offset)))
    }

    async fn open_write(&self, p: &str, offset: u64, truncate: bool) -> FsResult<Writer> {
        let np = path::normalize(p);
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            let tmp = std::env::temp_dir()
                .join(format!("cc_scp_w_{}_{}", std::process::id(), rand_u64()));
            let file = tokio::fs::File::create(&tmp)
                .await
                .map_err(|e| FsError::other(e.to_string()))?;
            return Ok(Box::pin(ScpTempWriter {
                file: Some(file),
                tmp,
                remote: np.clone(),
                session,
                finish_fut: None,
            }));
        }
        let handle = self
            .with_retry(move |k| {
                let q = np.clone();
                async move { k.open_write_handle(&q, truncate).await }
            })
            .await?;
        let (_, kernel) = self.link().await?;
        let kernel = kernel.expect("kernel установлен");
        Ok(Box::pin(RemoteWriter::new(kernel, handle, offset)))
    }

    async fn set_mtime(&self, p: &str, unix: i64) -> FsResult<()> {
        let np = path::normalize(p);
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            return sh_exec(
                &session,
                &format!("touch -d @{unix} {}", sh_quote(&np)),
                self.cfg.op_timeout,
            )
            .await
            .map(|_| ());
        }
        self.with_retry(move |k| {
            let q = np.clone();
            async move { k.set_mtime(&q, unix).await }
        })
        .await
    }

    async fn chmod(&self, p: &str, mode: u32) -> FsResult<()> {
        let np = path::normalize(p);
        let (_, kernel) = self.link().await?;
        if kernel.is_none() {
            let (session, _) = self.link().await?;
            return sh_exec(
                &session,
                &format!("chmod {mode:o} {}", sh_quote(&np)),
                self.cfg.op_timeout,
            )
            .await
            .map(|_| ());
        }
        self.with_retry(move |k| {
            let q = np.clone();
            async move { k.chmod(&q, mode & 0o7777).await }
        })
        .await
    }

    async fn close(&self) {
        let link = self.link.lock().await.take();
        self.alive.store(false, Ordering::SeqCst);
        if let Some(l) = link {
            if let Some(k) = &l.kernel {
                k.close();
            }
                                                l.session.disconnect().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_and_id() {
        let c = SftpConfig::new("10.0.0.5", 22, "tc");
        assert_eq!(c.label, "tc@10.0.0.5");
        assert_eq!(c.connect_timeout, Duration::from_secs(10));
        let f = SftpFs::new(
            c,
            PathBuf::from("/tmp/kh"),
            Arc::new(|_| PromptAnswer::Reject),
        );
        assert_eq!(f.id(), "sftp://tc@10.0.0.5:22");
        assert_eq!(f.kind(), SourceKind::Sftp);
                assert!(!f.is_alive());
    }

    #[test]
    fn stat_list_parse_file_with_spaces() {
        let e = parse_stat_list_line("81a4\t1234\t1600000000\t/etc/crystal/my file name.json")
            .expect("parse");
        assert_eq!(e.name, "my file name.json");
        assert_eq!(e.kind, EntryKind::File);
        assert_eq!(e.size, 1234);
        assert_eq!(e.modified, 1600000000);
        assert_eq!(e.mode, Some(0o644));
    }

    #[test]
    fn stat_list_parse_dir_and_symlink() {
        let d = parse_stat_list_line("41ed\t4096\t1600000001\t/srv/data").expect("dir");
        assert_eq!(d.kind, EntryKind::Dir);
        assert_eq!(d.size, 0);
        assert_eq!(d.mode, Some(0o755));

        let l = parse_stat_list_line("a1ff\t7\t1600000002\t/bin/lnk -> /real/target")
            .expect("symlink");
        assert_eq!(l.kind, EntryKind::Symlink);
        assert_eq!(l.name, "lnk");
        assert_eq!(l.size, 7);
    }

    #[test]
    fn stat_list_skips_junk_and_dots() {
        assert!(parse_stat_list_line("").is_none());
        assert!(parse_stat_list_line("zzzz\t1\t2\tname").is_none());
        assert!(parse_stat_list_line("81a4\t1\t2\t.").is_none());
        assert!(parse_stat_list_line("81a4\t1\t2\t..").is_none());
        assert!(parse_stat_list_line("81a4\t1\t2\t").is_none());
    }

    #[test]
    fn stat_simple_parse() {
        let e = parse_stat_simple_line("81a4\t42\t1700000000\n").expect("parse");
        assert_eq!(e.kind, EntryKind::File);
        assert_eq!(e.size, 42);
        assert_eq!(e.modified, 1700000000);
        assert!(parse_stat_simple_line("nope\n").is_none());
        assert!(parse_stat_simple_line("\n").is_none());
    }

    #[test]
    fn stat_cmds_are_lc_all_quoted() {
        let cmd = stat_list_cmd("'/etc/crystal cfg'");
        assert!(cmd.starts_with("LC_ALL=C stat -c '%f\\t%s\\t%Y\\t%n' '/etc/crystal cfg'/*"));
        assert!(cmd.contains("'/etc/crystal cfg'/.[!.]*"));
        assert!(cmd.ends_with("2>/dev/null"));
        let one = stat_one_cmd("'/tmp/a b.sh'");
        assert_eq!(one, "LC_ALL=C stat -c '%f\\t%s\\t%Y' '/tmp/a b.sh'");
    }
}
