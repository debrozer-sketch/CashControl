//! PTY-канал терминала: актёр с командным инбоксом.
//!
//! Поля russh::Channel pub(crate) — снаружи канал нельзя держать в
//! Mutex (blocking_lock из GUI против await'а читателя = дедлок):
//! PtySession держит unbounded-sender команд PtyCmd, читатель-таск в
//! select! по {cmd_rx, channel.wait(), shared.token}. Канал берётся
//! МИМО семафора channel_limit: живой терминал не съедает один из
//! четырёх каналов кассы (лимит pty — отдельный once-слот).
//!
//! Владение без циклов: читатель-таск не держит PtySession (только
//! клон alive-флага и sender событий); Shared хранит PtyLink
//! {event_tx, alive} — disconnected рассылает PtyClosed без Arc.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use russh::client;
use russh::ChannelMsg;
use thiserror::Error;
use tokio::sync::mpsc;

use crate::pty_decoder::PtyDecoder;

/// События pty для poll().
#[derive(Debug, Clone, PartialEq)]
pub enum PtyEvent {
    /// Декодированный текст (utf-8/cp1251 — решение в ядре).
    Data(String),
    /// Канал закрыт; код выхода (None — сервер не успел сообщить).
    Closed {
        exit_code: Option<i32>,
        reason: Option<String>,
    },
}

#[derive(Debug, Error)]
pub enum PtyError {
    #[error("нет соединения с кассой")]
    NotConnected,
    #[error("pty уже открыт: один терминал на сессию")]
    AlreadyOpen,
    #[error("сессия прервана")]
    Aborted,
    #[error("ошибка транспорта: {0}")]
    Transport(String),
}

impl From<russh::Error> for PtyError {
    fn from(err: russh::Error) -> Self {
        Self::Transport(err.to_string())
    }
}

enum PtyCmd {
    Write(Vec<u8>),
    Resize(u32, u32),
    Close,
}

/// Ссылка на живой pty в Shared: disconnected/abort закрывают через
/// неё, не имея Arc<PtySession> (нет цикла владения).
#[derive(Clone)]
pub(crate) struct PtyLink {
    event_tx: mpsc::Sender<PtyEvent>,
    alive: Arc<AtomicBool>,
}

impl PtyLink {
    /// Закрытие со стороны сессии (разрыв сети, abort).
    pub(crate) fn shutdown(&self, reason: &str) {
        if self.alive.swap(false, Ordering::SeqCst) {
            let reason = reason.to_string();
            let event_tx = self.event_tx.clone();
            tokio::spawn(async move {
                let _ = event_tx
                    .send(PtyEvent::Closed {
                        exit_code: None,
                        reason: Some(reason),
                    })
                    .await;
            });
        }
    }
}

/// Разовый слот pty сессии: один терминал на соединение.
#[derive(Default)]
pub(crate) struct PtySlots {
    pub(crate) link: Mutex<Option<PtyLink>>,
}

impl PtySlots {
    /// Закрыть активный pty (disconnect/abort сессии).
    pub(crate) fn close_active(&self, reason: &str) {
        if let Ok(mut guard) = self.link.lock() {
            if let Some(link) = guard.take() {
                link.shutdown(reason);
            }
        }
    }
}

/// Владелец PTY-канала со стороны Python (Arc из pty_open).
pub struct PtySession {
    cmd_tx: mpsc::UnboundedSender<PtyCmd>,
    events: Mutex<mpsc::Receiver<PtyEvent>>,
    alive: Arc<AtomicBool>,
}

impl PtySession {
    /// Команда в инбокс читателя — синхронно, без block_on (GUI-поток).
    pub fn write(&self, data: &[u8]) {
        if self.alive.load(Ordering::SeqCst) {
            let _ = self.cmd_tx.send(PtyCmd::Write(data.to_vec()));
        }
    }

    /// window_change; разворот rows/cols — на границе моста
    /// (адаптер PtyStream хранит rows-first).
    pub fn resize(&self, cols: u32, rows: u32) {
        if self.alive.load(Ordering::SeqCst) {
            let _ = self.cmd_tx.send(PtyCmd::Resize(cols, rows));
        }
    }

    /// Закрытие канала: команда читателю + сброс alive.
    pub fn close(&self) {
        if self.alive.swap(false, Ordering::SeqCst) {
            let _ = self.cmd_tx.send(PtyCmd::Close);
        }
    }

    /// Неблокирующее вычитывание события (poll-модель, QTimer 16 мс).
    pub fn poll(&self) -> Option<PtyEvent> {
        self.events
            .try_lock()
            .ok()
            .and_then(|mut rx| rx.try_recv().ok())
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.close();
    }
}

/// Открыть PTY-канал: request_pty + request_shell + читатель-актёр.
/// Вызывается из SshSession::pty_open после is_connected-гейта.
pub(crate) async fn open_pty(
    shared: &Arc<crate::session::Shared>,
    cols: u32,
    rows: u32,
    term: &str,
) -> Result<Arc<PtySession>, PtyError> {
    if shared.token.is_cancelled() {
        return Err(PtyError::Aborted);
    }
    if shared.pty_slots.link.lock().unwrap().is_some() {
        return Err(PtyError::AlreadyOpen);
    }
    let handle = shared
        .handle
        .lock()
        .await
        .as_ref()
        .ok_or(PtyError::NotConnected)?
        .clone();

    let mut channel: russh::Channel<client::Msg> = handle.channel_open_session().await?;
    // want_reply=false — паритет examples: отказ pty виден по смерти
    // канала (OpenFailure/None), Success/Failure читать не нужно.
    channel
        .request_pty(false, term, cols, rows, 0, 0, &[])
        .await?;
    channel.request_shell(false).await?;

    let (event_tx, event_rx) = mpsc::channel::<PtyEvent>(256);
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<PtyCmd>();
    let alive = Arc::new(AtomicBool::new(true));

    *shared.pty_slots.link.lock().unwrap() = Some(PtyLink {
        event_tx: event_tx.clone(),
        alive: alive.clone(),
    });

    let session_alive = alive.clone();
    let token = shared.token.clone();
    tokio::spawn(async move {
        let mut decoder = PtyDecoder::default();
        let mut exit_code: Option<i32> = None;
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                cmd = cmd_rx.recv() => match cmd {
                    Some(PtyCmd::Write(data)) => {
                        if channel.data(&data[..]).await.is_err() {
                            break;
                        }
                    }
                    Some(PtyCmd::Resize(cols, rows)) => {
                        let _ = channel.window_change(cols, rows, 0, 0).await;
                    }
                    Some(PtyCmd::Close) | None => break,
                },
                msg = channel.wait() => match msg {
                    Some(ChannelMsg::Data { ref data }) => {
                        let text = decoder.push(data);
                        if !text.is_empty()
                            && event_tx.send(PtyEvent::Data(text)).await.is_err()
                        {
                            break;
                        }
                    }
                    // PTY сливает stderr в stdout сам; ветка для полноты.
                    Some(ChannelMsg::ExtendedData { ref data, .. }) => {
                        let text = decoder.push(data);
                        if !text.is_empty()
                            && event_tx.send(PtyEvent::Data(text)).await.is_err()
                        {
                            break;
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        exit_code = Some(exit_status as i32);
                    }
                    // Eof не завершает: exit code приходит до Close;
                    // закрытие по первому из трёх теряло бы код.
                    Some(ChannelMsg::Eof) => continue,
                    Some(ChannelMsg::Close) | None => break,
                    Some(_) => continue,
                },
            }
        }
        // Финал: флаш хвоста + ровно одно PtyClosed.
        let _ = channel.close().await;
        if let Some(tail) = decoder.flush() {
            let _ = event_tx.send(PtyEvent::Data(tail)).await;
        }
        if session_alive.swap(false, Ordering::SeqCst) {
            let _ = event_tx
                .send(PtyEvent::Closed {
                    exit_code,
                    reason: None,
                })
                .await;
        }
    });

    Ok(Arc::new(PtySession {
        cmd_tx,
        events: Mutex::new(event_rx),
        alive,
    }))
}
