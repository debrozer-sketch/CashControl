//! Сессия: два таска над разделённым соединением.
//!
//! Reader владеет половиной чтения и читает сообщения СТРОГО атомарно —
//! никаких select! вокруг read_event: отмена посреди чтения теряет
//! недочитанные байты и рвёт кадрирование (на живой кассе это давало
//! «незапрошенное кодирование -1» под мышным трафиком).
//! Writer владеет половиной записи: команды ввода и запросы кадров;
//! write_all не отменяется посреди записи.
//! UI-агностик: знает только RFB и tokio.

use std::time::Duration;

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

/// Сигнал от reader к writer: кадр полностью декодирован.
#[derive(Debug)]
enum Ctrl {
    FrameDone,
}

/// Ручка сессии: события вычитываются, команды отправляются.
pub struct SessionHandle {
    events: mpsc::Receiver<Result<VncEvent, VncError>>,
    cmds: mpsc::Sender<Cmd>,
}

impl SessionHandle {
    /// Следующее событие сессии. None — сессия завершена.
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

/// Подключиться и запустить пару тасков. Возвращает handle немедленно
/// после рукопожатия; кадры и статусы текут в канал.
pub async fn spawn(host: &str, port: u16, depth: Depth) -> Result<SessionHandle, VncError> {
    let mut client = RfbClient::connect(host, port, depth, Duration::from_secs(5)).await?;
    let width = client.width;
    let height = client.height;


    // Стартовый порядок 3.x: формат пикселей, кодирования, полный запрос.
    // Формат анонсируется всегда: серверный дефолт может не совпасть с
    // запрошенной глубиной (bpp8 против 32-битного дефолта x11vnc) —
    // без SetPixelFormat декодирование едет и рвёт фрейминг.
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

    // Reader: чистый цикл чтения. read_event не выбирается в select! —
    // будущее чтения не должно отменяться.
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
                Ok(None) => {} // colormap/bell/cuttext поглощены
                Err(err) => {
                    let _ = reader_event_tx.send(Err(err)).await;
                    break;
                }
            }
        }
        let _ = reader_event_tx.send(Ok(VncEvent::Closed)).await;
    });

    // Writer: команды ввода + запросы кадров после каждого кадра.
    // recv() каналов отмено-безопасен; write_all живёт вне select!.
    let writer_event_tx = event_tx.clone();
    tokio::spawn(async move {
        // Смена глубины применяется только на границе кадра: пока у сервера
        // есть outstanding-запрос, ответ идёт в СТАРОМ формате — наивный
        // SetPixelFormat посреди потока даёт мусорный кадр (как в vnc_worker
        // CashControl_3, где этот порядок был вылизан).
        let mut pending_depth: Option<Depth> = None;
        loop {
            // biased: команды имеют приоритет над кадрами — SetDepth,
            // пришедший до кадра, применится на его границе.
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
        // writer выходит раньше reader (Cmd::Close): закрытие записи
        // заставит сервер закрыть соединение, reader увидит EOF и
        // пришлёт Closed. Здесь финальное событие не дублируется.
    });

    Ok(SessionHandle {
        events: event_rx,
        cmds: cmd_tx,
    })
}

