//! ShellSession: команды через один долгоживущий канал `shell`.
//!
//! Кусок 8. dropbear (TinyCore) перестаёт подтверждать открытие
//! новых каналов после нескольких exec — обход питоновской версии:
//! один persist-shell, каждая команда рамится токеном, из потока
//! вычленяется код выхода (порт shell_runner.py 1:1). Рамка мержит
//! stderr в stdout (`2>&1`) — ShellResult.stderr всегда пуст, как в _3.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use russh::client;
use russh::ChannelMsg;
use tokio::sync::{Mutex, Semaphore};

use crate::session::{SshError, Shared};

/// Результат shell-команды: слитый вывод и код выхода.
#[derive(Debug, Clone)]
pub struct ShellRunResult {
    pub stdout: Vec<u8>,
    pub exit_code: i32,
}

/// Чистые функции рамки: сборка команды и разбор потока. Вынесены из
/// сессии, чтобы тестировать без живого сервера.
pub struct ShellFrame;

impl ShellFrame {
    /// `{ cmd; } 2>&1; printf '\n{token}:%s\n' "$?"` — паритет
    /// shell_runner.py: stderr слит, код выхода — токен-строкой.
    pub fn build(token: &str, command: &str) -> String {
        format!("{{ {command}; }} 2>&1; printf '\\n{token}:%s\\n' \"$?\"")
    }

    /// Разбор потока: вывод до маркера (без пустой строки-разделителя,
    /// которую printf начинает с '\n') и код выхода. None — маркера
    /// в потоке нет (команда ещё работает).
    pub fn extract(stream: &[u8], token: &[u8]) -> Option<(Vec<u8>, i32)> {
        // printf начинает строку маркера с '\n' — ищем его вместе с
        // токеном, чтобы не зацепить чужой вывод с совпадающим текстом.
        let mut needle = Vec::with_capacity(token.len() + 2);
        needle.push(b'\n');
        needle.extend_from_slice(token);
        needle.push(b':');
        let pos = stream
            .windows(needle.len())
            .position(|w| w == needle.as_slice())?;
        let rest = &stream[pos + needle.len()..];
        let line_end = rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
        let rc = std::str::from_utf8(&rest[..line_end])
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(1);
        Some((stream[..pos].to_vec(), rc))
    }
}

/// Долгоживущий shell-канал: run() сериализован, мёртвый канал
/// пересоздаётся при следующем вызове (паритет _ensure_process).
pub(crate) struct ShellSession {
    shared: Arc<Shared>,
    channel_limit: Arc<Semaphore>,
    channel: Mutex<Option<russh::Channel<client::Msg>>>,
    seq: AtomicU64,
    default_timeout: Duration,
}

impl ShellSession {
    pub(crate) fn new(
        shared: Arc<Shared>,
        channel_limit: Arc<Semaphore>,
        default_timeout: Duration,
    ) -> Self {
        Self {
            shared,
            channel_limit,
            channel: Mutex::new(None),
            seq: AtomicU64::new(0),
            default_timeout,
        }
    }

    async fn ensure_channel(&self) -> Result<russh::Channel<client::Msg>, SshError> {
        let mut guard = self.channel.lock().await;
        // Состояние мёртвого канала узнаём только из wait() (russh не
        // даёт запроса received-eof): Eof/Close в цикле run() чистят
        // state, а застрявший между командами EOF проявится первым же
        // чтением — run() вернёт ошибку, следующий пересоздаст канал
        // (паритет stdout.at_eof() питоновской версии с той же ценой).
        if let Some(ch) = guard.take() {
            return Ok(ch);
        }
        let handle = self
            .shared
            .handle
            .lock()
            .await
            .as_ref()
            .ok_or_else(|| SshError::Disconnected("нет соединения".into()))?
            .clone();
        let opened = tokio::time::timeout(self.default_timeout, handle.channel_open_session())
            .await
            .map_err(|_| SshError::Disconnected("таймаут открытия shell-канала".into()))??;
        // Канал без программы: просим shell (паритет create_process _3).
        // want_reply=false — как в pty.rs; реплай Success иначе вязнет
        // во внутренней очереди канала и первый data() молчит.
        opened.request_shell(false).await?;
        Ok(opened)
    }

    /// Выполнить команду: рамка, чтение до маркера, таймаут со сбросом
    /// канала (паритет _abort: следующий run пересоздаст канал).
    pub(crate) async fn run(
        &self,
        command: &str,
        timeout: Option<Duration>,
    ) -> Result<ShellRunResult, SshError> {
        let _permit = self.channel_limit.clone().acquire_owned().await.map_err(|_| {
            SshError::Disconnected("пул каналов закрыт".into())
        })?;
        let effective = timeout.unwrap_or(self.default_timeout);
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let token = format!("RF{seq}_{:08x}", seq as u32 ^ 0x9E3779B9);
        let mut channel = self.ensure_channel().await?;

        let frame = ShellFrame::build(&token, command);
        // Хвостовой '\n' ОБЯЗАТЕЛЕН: shell читает построчно, без него
        // команда не отправляется (молчание до таймаута).
        let mut line = frame.into_bytes();
        line.push(b'\n');
        if tokio::time::timeout(effective, channel.data(line.as_slice()))
            .await
            .is_err()
        {
            self.abort_channel().await;
            return Err(SshError::CommandTimeout);
        }

        let deadline = tokio::time::Instant::now() + effective;
        let mut buf: Vec<u8> = Vec::new();
        let token_bytes = token.as_bytes();
        loop {
            if let Some((out, rc)) = ShellFrame::extract(&buf, token_bytes) {
                // Канал возвращается в state для следующей команды.
                self.channel.lock().await.replace(channel);
                return Ok(ShellRunResult {
                    stdout: out,
                    exit_code: rc,
                });
            }
            let msg = tokio::select! {
                _ = self.shared.token.cancelled() => {
                    self.abort_channel().await;
                    return Err(SshError::Disconnected("сессия прервана".into()));
                }
                _ = tokio::time::sleep_until(deadline) => {
                    self.abort_channel().await;
                    return Err(SshError::CommandTimeout);
                }
                m = channel.wait() => m,
            };
            match msg {
                Some(ChannelMsg::Data { ref data }) => buf.extend_from_slice(data),
                // Eof без маркера: shell умер на сервере (паритет
                // "Интерактивный shell завершился"). Close — то же.
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => {
                    *self.channel.lock().await = None;
                    return Err(SshError::Disconnected(
                        "shell-канал закрыт сервером".into(),
                    ));
                }
                Some(_) => {}
            }
        }
    }

    /// Сбросить канал (таймаут/отмена): следующий run откроет новый.
    async fn abort_channel(&self) {
        if let Some(ch) = self.channel.lock().await.take() {
            let _ = ch.close().await;
        }
    }
}
