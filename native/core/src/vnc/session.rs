
use std::time::Duration;

use tokio::sync::mpsc;

use super::{Depth, RfbClient, VncError, VncEvent};

#[derive(Debug, Clone)]
pub enum Cmd {
    Pointer { x: u16, y: u16, mask: u8 },
    Key { keysym: u32, down: bool },
    SetDepth(Depth),
    Close,
}

#[derive(Debug)]
enum Ctrl {
    FrameDone,
}

pub struct SessionHandle {
    events: mpsc::Receiver<Result<VncEvent, VncError>>,
    cmds: mpsc::Sender<Cmd>,
}

impl SessionHandle {
        pub async fn next_event(&mut self) -> Option<Result<VncEvent, VncError>> {
        self.events.recv().await
    }

            pub fn try_next_event(&mut self) -> Option<Result<VncEvent, VncError>> {
        self.events.try_recv().ok()
    }

    pub async fn command(&self, cmd: Cmd) -> Result<(), VncError> {
        self.cmds
            .send(cmd)
            .await
            .map_err(|_| VncError::Protocol("сессия VNC завершена".into()))
    }
}

pub async fn spawn(host: &str, port: u16, depth: Depth) -> Result<SessionHandle, VncError> {
    let mut client = RfbClient::connect(host, port, depth, Duration::from_secs(5)).await?;
    let width = client.width;
    let height = client.height;

                    client.send_pixel_format().await?;
    client.send_encodings().await?;
    client.request_update(false).await?;

    let (mut reader, mut writer) = client.into_parts();

    let (event_tx, event_rx) = mpsc::channel(64);
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Cmd>(16);
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<Ctrl>(16);

    let connected_tx = event_tx.clone();
    let _ = connected_tx
        .send(Ok(VncEvent::Connected { width, height }))
        .await;

            let reader_event_tx = event_tx.clone();
    tokio::spawn(async move {
        loop {
            match reader.read_event().await {
                Ok(Some(VncEvent::Frame { patches })) => {
                    let frame = VncEvent::Frame { patches };
                    if reader_event_tx.send(Ok(frame)).await.is_err() {
                        break;
                    }
                    if ctrl_tx.send(Ctrl::FrameDone).await.is_err() {
                        break;
                    }
                }
                Ok(Some(event)) => {
                    if reader_event_tx.send(Ok(event)).await.is_err() {
                        break;
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    let _ = reader_event_tx.send(Err(err)).await;
                    break;
                }
            }
        }
        let _ = reader_event_tx.send(Ok(VncEvent::Closed)).await;
    });

            let writer_event_tx = event_tx.clone();
    tokio::spawn(async move {
                                        let mut pending_depth: Option<Depth> = None;
        loop {
                                    tokio::select! {
                biased;
                cmd = cmd_rx.recv() => match cmd {
                    None | Some(Cmd::Close) => break,
                    Some(Cmd::Pointer { x, y, mask }) => {
                        if let Err(err) = writer.send_pointer(x, y, mask).await {
                            let _ = writer_event_tx.send(Err(err)).await;
                            break;
                        }
                    }
                    Some(Cmd::Key { keysym, down }) => {
                        if let Err(err) = writer.send_key(down, keysym).await {
                            let _ = writer_event_tx.send(Err(err)).await;
                            break;
                        }
                    }
                    Some(Cmd::SetDepth(new_depth)) => {
                        pending_depth = Some(new_depth);
                    }
                },
                ctrl = ctrl_rx.recv() => match ctrl {
                    None => break,
                    Some(Ctrl::FrameDone) => {
                        let sent = if let Some(new_depth) = pending_depth.take() {
                            writer.set_depth(new_depth).await
                        } else {
                            writer.request_update(true).await
                        };
                        if let Err(err) = sent {
                            let _ = writer_event_tx.send(Err(err)).await;
                            break;
                        }
                    }
                },
            }
        }
                            });

    Ok(SessionHandle {
        events: event_rx,
        cmds: cmd_tx,
    })
}
