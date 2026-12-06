
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use russh::client;
use russh::ChannelMsg;
use thiserror::Error;
use tokio::sync::mpsc;

use crate::pty_decoder::PtyDecoder;

#[derive(Debug, Clone, PartialEq)]
pub enum PtyEvent {
        Data(String),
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

#[derive(Clone)]
pub(crate) struct PtyLink {
    event_tx: mpsc::Sender<PtyEvent>,
    alive: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
}

impl PtyLink {
        pub(crate) fn shutdown(&self, reason: &str) {
        if self.alive.swap(false, Ordering::SeqCst) {
            let reason = reason.to_string();
            let event_tx = self.event_tx.clone();
            let notify = self.notify.clone();
            tokio::spawn(async move {
                let _ = event_tx
                    .send(PtyEvent::Closed {
                        exit_code: None,
                        reason: Some(reason),
                    })
                    .await;
                notify.notify_one();
            });
        }
    }
}

#[derive(Default)]
pub(crate) struct PtySlots {
    pub(crate) link: Mutex<Option<PtyLink>>,
}

impl PtySlots {
        pub(crate) fn close_active(&self, reason: &str) {
        if let Ok(mut guard) = self.link.lock() {
            if let Some(link) = guard.take() {
                link.shutdown(reason);
            }
        }
    }
}

pub struct PtySession {
    cmd_tx: mpsc::UnboundedSender<PtyCmd>,
    events: Mutex<mpsc::Receiver<PtyEvent>>,
    alive: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
}

impl PtySession {
        pub fn write(&self, data: &[u8]) {
        if self.alive.load(Ordering::SeqCst) {
            let _ = self.cmd_tx.send(PtyCmd::Write(data.to_vec()));
        }
    }

            pub fn resize(&self, cols: u32, rows: u32) {
        if self.alive.load(Ordering::SeqCst) {
            let _ = self.cmd_tx.send(PtyCmd::Resize(cols, rows));
        }
    }

        pub fn close(&self) {
        if self.alive.swap(false, Ordering::SeqCst) {
            let _ = self.cmd_tx.send(PtyCmd::Close);
        }
    }

        pub fn poll(&self) -> Option<PtyEvent> {
        self.events
            .try_lock()
            .ok()
            .and_then(|mut rx| rx.try_recv().ok())
    }

    /// Пробуждается при каждом новом PtyEvent в очереди (коалесцирует).
    pub fn notifier(&self) -> Arc<tokio::sync::Notify> {
        self.notify.clone()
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
            channel
        .request_pty(false, term, cols, rows, 0, 0, &[])
        .await?;
    channel.request_shell(false).await?;

    let (event_tx, event_rx) = mpsc::channel::<PtyEvent>(256);
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<PtyCmd>();
    let alive = Arc::new(AtomicBool::new(true));
    let notify = Arc::new(tokio::sync::Notify::new());

    *shared.pty_slots.link.lock().unwrap() = Some(PtyLink {
        event_tx: event_tx.clone(),
        alive: alive.clone(),
        notify: notify.clone(),
    });

    let session_alive = alive.clone();
    let token = shared.token.clone();
    let task_notify = notify.clone();
    tokio::spawn(async move {
        let notify = task_notify;
        let mut decoder = PtyDecoder::default();
        let mut exit_code: Option<i32> = None;
        async fn push_event(
            event_tx: &mpsc::Sender<PtyEvent>,
            notify: &tokio::sync::Notify,
            ev: PtyEvent,
        ) -> bool {
            let sent = event_tx.send(ev).await.is_ok();
            if sent {
                notify.notify_one();
            }
            sent
        }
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
                            && !push_event(&event_tx, &notify, PtyEvent::Data(text)).await
                        {
                            break;
                        }
                    }
                                        Some(ChannelMsg::ExtendedData { ref data, .. }) => {
                        let text = decoder.push(data);
                        if !text.is_empty()
                            && !push_event(&event_tx, &notify, PtyEvent::Data(text)).await
                        {
                            break;
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        exit_code = Some(exit_status as i32);
                    }
                                                            Some(ChannelMsg::Eof) => continue,
                    Some(ChannelMsg::Close) | None => break,
                    Some(_) => continue,
                },
            }
        }
                let _ = channel.close().await;
        if let Some(tail) = decoder.flush() {
            let _ = push_event(&event_tx, &notify, PtyEvent::Data(tail)).await;
        }
        if session_alive.swap(false, Ordering::SeqCst) {
            let _ = push_event(
                &event_tx,
                &notify,
                PtyEvent::Closed {
                    exit_code,
                    reason: None,
                },
            )
            .await;
        }
    });

    Ok(Arc::new(PtySession {
        cmd_tx,
        events: Mutex::new(event_rx),
        alive,
        notify: notify.clone(),
    }))
}
