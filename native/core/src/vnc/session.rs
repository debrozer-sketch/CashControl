//! Сессия-актёр: владеет RfbClient в отдельной таске, события — в канал,
//! команды — из канала. UI-агностик: знает только RFB и tokio.

use std::time::Duration;

use tokio::net::TcpStream;
use tokio::sync::mpsc;

use super::{Depth, RfbClient, VncError, VncEvent};

/// Команды сессии от владельца handle (моста/GUI).
#[derive(Debug, Clone)]
pub enum Cmd {
    Pointer { x: u16, y: u16, mask: u8 },
    Key { keysym: u32, down: bool },
    SetDepth(Depth),
    Close,
}

/// Ручка сессии: события вычитываются, команды отправляются.
pub struct SessionHandle {
    events: mpsc::Receiver<Result<VncEvent, VncError>>,
    cmds: mpsc::Sender<Cmd>,
}

impl SessionHandle {
    /// Следующее событие сессии. None — актёр завершён.
    pub async fn next_event(&mut self) -> Option<Result<VncEvent, VncError>> {
        self.events.recv().await
    }

    /// Неблокирующее вычитывание: Some — событие, None — очередь пуста
    /// либо сессия завершена. Для поллинга из внешнего цикла (мост/GUI).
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

/// Подключиться и запустить актёра. Возвращает handle немедленно после
/// рукопожатия; кадры и статусы текут в канал.
pub async fn spawn(host: &str, port: u16, depth: Depth) -> Result<SessionHandle, VncError> {
    let stream = tokio::time::timeout(
        Duration::from_secs(5),
        TcpStream::connect((host, port)),
    )
    .await
    .map_err(|_| VncError::Protocol("таймаут подключения к VNC".into()))?
    .map_err(VncError::Connect)?;

    let mut client = RfbClient::handshake(stream, depth).await?;
    let width = client.width;
    let height = client.height;

    let (event_tx, event_rx) = mpsc::channel(64);
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Cmd>(16);

    tokio::spawn(async move {
        let _ = event_tx
            .send(Ok(VncEvent::Connected { width, height }))
            .await;

        // Первый полный запрос кадра сразу после рукопожатия. Формат
        // пикселей announcing всегда: серверный дефолт может не совпасть
        // с запрошенной глубиной (bpp8 против 32-битного дефолта x11vnc) —
        // без SetPixelFormat декодирование едет и рвёт фрейминг.
        if let Err(err) = client.send_pixel_format().await {
            let _ = event_tx.send(Err(err)).await;
            return;
        }
        if let Err(err) = client.send_encodings().await {
            let _ = event_tx.send(Err(err)).await;
            return;
        }
        if let Err(err) = client.request_update(false).await {
            let _ = event_tx.send(Err(err)).await;
            return;
        }

        // Смена глубины применяется только на границе кадра: пока у сервера
        // есть outstanding-запрос, ответ идёт в СТАРОМ формате — наивный
        // SetPixelFormat посреди потока даёт мусорный кадр (как в vnc_worker
        // CashControl_3, где этот порядок был вылизан).
        let mut pending_depth: Option<Depth> = None;

        loop {
            tokio::select! {
                cmd = cmd_rx.recv() => match cmd {
                    None | Some(Cmd::Close) => break,
                    Some(Cmd::Pointer { x, y, mask }) => {
                        if let Err(err) = client.send_pointer(x, y, mask).await {
                            let _ = event_tx.send(Err(err)).await;
                            break;
                        }
                    }
                    Some(Cmd::Key { keysym, down }) => {
                        if let Err(err) = client.send_key(down, keysym).await {
                            let _ = event_tx.send(Err(err)).await;
                            break;
                        }
                    }
                    Some(Cmd::SetDepth(new_depth)) => {
                        pending_depth = Some(new_depth);
                    }
                },
                event = client.read_event() => match event {
                    Ok(Some(VncEvent::Frame { patches })) => {
                        // После отрисованного кадра — инкремент, а при
                        // отложенной смене глубины: формат + полный запрос.
                        let frame = VncEvent::Frame { patches };
                        if event_tx.send(Ok(frame)).await.is_err() {
                            break;
                        }
                        let sent = if let Some(new_depth) = pending_depth.take() {
                            client.set_depth(new_depth).await
                        } else {
                            client.request_update(true).await
                        };
                        if let Err(err) = sent {
                            let _ = event_tx.send(Err(err)).await;
                            break;
                        }
                    }
                    Ok(Some(event)) => {
                        if event_tx.send(Ok(event)).await.is_err() {
                            break;
                        }
                    }
                    Ok(None) => {} // colormap/bell/cuttext уже поглощены
                    Err(VncError::Io(ref err))
                        if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                    {
                        let _ = event_tx.send(Ok(VncEvent::Closed)).await;
                        break;
                    }
                    Err(err) => {
                        let _ = event_tx.send(Err(err)).await;
                        break;
                    }
                },
            }
        }
        let _ = event_tx.send(Ok(VncEvent::Closed)).await;
    });

    Ok(SessionHandle {
        events: event_rx,
        cmds: cmd_tx,
    })
}

