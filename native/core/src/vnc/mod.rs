//! RFB-клиент VNC (vnc_preview.py 3.x, воссоздание на Rust).
//!
//! Протокол: только RFB 3.x, аутентификация None, кодирования
//! Raw + CopyRect + DesktopSize (как в 3.x — остальное не анонсируется,
//! незапрошенное кодирование = ошибка кадрирования). Кадровый буфер
//! живёт здесь; наружу — RGBA-снимок (формат rgba8888).
//!
//! Глубины цвета — пресеты 3.x: 8 бит (индексированная палитра сервера),
//! 16 бит (RGB565), 32 бита (True Color, little-endian BGRX на проводе).
//!
//! Чтение и запись разделены (RfbReader/RfbWriter над половинками
//! TcpStream): чтение сообщения сервера — атомарная операция, которую
//! нельзя отменять посреди (потеря байтов = десинхронизация кадрирования,
//! на живой кассе проявлялась как «незапрошенное кодирование -1»).

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;

mod session;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod tests;

pub use session::{spawn, Cmd, SessionHandle};

/// Максимальный размер кадра: 64M пикселей ≈ 244 MiB RGBA (3.x).
pub const MAX_FRAMEBUFFER_PIXELS: u64 = 64_000_000;
const MAX_SERVER_TEXT: u64 = 1_048_576;

#[derive(Debug, thiserror::Error)]
pub enum VncError {
    #[error("Нет соединения: {0}")]
    Connect(#[source] std::io::Error),
    #[error("{0}")]
    Protocol(String),
    #[error("Ввод-вывод VNC: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    Bpp8,
    Bpp16,
    Bpp32,
}

impl Depth {
    fn code(self) -> u8 {
        match self {
            Depth::Bpp8 => 0,
            Depth::Bpp16 => 1,
            Depth::Bpp32 => 2,
        }
    }

    fn from_code(code: u8) -> Depth {
        match code {
            0 => Depth::Bpp8,
            1 => Depth::Bpp16,
            _ => Depth::Bpp32,
        }
    }

    fn bpp(self) -> u16 {
        match self {
            Depth::Bpp8 => 8,
            Depth::Bpp16 => 16,
            Depth::Bpp32 => 32,
        }
    }

    /// Пресет 3.x: (depth, true_colour, r_max, g_max, b_max, shifts).
    fn wire(self) -> [u8; 16] {
        let mut fmt = [0u8; 16];
        fmt[0] = self.bpp() as u8;
        match self {
            Depth::Bpp8 => {
                // true_colour = 0: сервер шлёт SetColourMapEntries.
                fmt[1] = 8;
                fmt[2] = 0; // big-endian flag off
                fmt[3] = 0;
            }
            Depth::Bpp16 => {
                fmt[1] = 16;
                fmt[2] = 0;
                fmt[3] = 1;
                fmt[4..6].copy_from_slice(&31u16.to_be_bytes());
                fmt[6..8].copy_from_slice(&63u16.to_be_bytes());
                fmt[8..10].copy_from_slice(&31u16.to_be_bytes());
                fmt[10] = 11;
                fmt[11] = 5;
                fmt[12] = 0;
            }
            Depth::Bpp32 => {
                fmt[1] = 24;
                fmt[2] = 0;
                fmt[3] = 1;
                fmt[4..6].copy_from_slice(&255u16.to_be_bytes());
                fmt[6..8].copy_from_slice(&255u16.to_be_bytes());
                fmt[8..10].copy_from_slice(&255u16.to_be_bytes());
                fmt[10] = 16;
                fmt[11] = 8;
                fmt[12] = 0;
            }
        }
        fmt
    }
}

/// Патч кадра: прямоугольник в RGBA (rgba8888), готовый к отрисовке.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RectPatch {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

/// События клиента для цикла рендера.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VncEvent {
    /// Рукопожатие завершено: размеры рабочего стола.
    Connected { width: u16, height: u16 },
    /// Обновились прямоугольники: патчи применены в кадровый буфер.
    Frame { patches: Vec<RectPatch> },
    /// Сервер сменил размер рабочего стола (буфер перезаполнен нулями).
    Resized { width: u16, height: u16 },
    /// Bell — только consumes байт (3.x).
    Bell,
    /// Соединение закрыто сервером.
    Closed,
}

/// Половинки соединения после разделения. Owned-варианты: drop write-половины
/// закрывает запись (FIN) — иначе Cmd::Close не закрывает соединение.
type ReadHalfTcp = OwnedReadHalf;
type WriteHalfTcp = OwnedWriteHalf;

/// Рукопожатие над парой потоков (чтение/запись). Возвращает
/// reader/writer с разделяемой глубиной декодирования.
async fn handshake<R, W>(
    read: R,
    write: W,
    depth: Depth,
) -> Result<(RfbReader<R>, RfbWriter<W>), VncError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    // Зависший сервер (занятый/полумёртвый x11vnc) не должен вешать
    // подключение навсегда: ретраи вверх по стеку перезапускают сессию.
    tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake_inner(read, write, depth))
        .await
        .map_err(|_| VncError::Protocol("Таймаут рукопожатия RFB (сервер не отвечает)".into()))?
}

const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn handshake_inner<R, W>(
    mut read: R,
    mut write: W,
    depth: Depth,
) -> Result<(RfbReader<R>, RfbWriter<W>), VncError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    // Сервер: "RFB 003.008\n".
    let mut version = [0u8; 12];
    read.read_exact(&mut version).await?;
    if !version.starts_with(b"RFB ") || version[11] != b'\n' {
        return Err(VncError::Protocol(
            "Сервер прислал некорректную версию RFB".into(),
        ));
    }
    let text = String::from_utf8_lossy(&version);
    let minor: u8 = text
        .get(8..11)
        .and_then(|m| m.parse().ok())
        .ok_or_else(|| VncError::Protocol("Некорректная версия RFB".into()))?;
    // Переговоры: 8 → 3.8, 7 → 3.7, иначе 3.3 (фрагильность 3.x).
    let negotiated = match minor {
        8..=255 => 8u8,
        7 => 7,
        _ => 3,
    };
    write
        .write_all(format!("RFB 003.{negotiated:03}\n").as_bytes())
        .await?;

    if negotiated == 3 {
        // RFB 3.3: сервер сам называет тип (u32). Только None (1).
        let mut buf = [0u8; 4];
        read.read_exact(&mut buf).await?;
        let security = u32::from_be_bytes(buf);
        if security == 0 {
            return Err(VncError::Protocol("Сервер отказал".into()));
        }
        if security != 1 {
            return Err(VncError::Protocol(format!(
                "Неподдерживаемый тип аутентификации VNC: {security}"
            )));
        }
    } else {
        let mut count = [0u8; 1];
        read.read_exact(&mut count).await?;
        if count[0] == 0 {
            return Err(VncError::Protocol("Сервер отказал".into()));
        }
        let mut types = vec![0u8; count[0] as usize];
        read.read_exact(&mut types).await?;
        if !types.contains(&1) {
            return Err(VncError::Protocol(if types.contains(&2) {
                "Сервер требует пароль VNC; запустите x11vnc с -nopw".into()
            } else {
                format!("Неподдерживаемый тип аутентификации VNC: {:?}", types)
            }));
        }
        write.write_all(&[1]).await?; // SecurityType: None
        let mut result = [0u8; 4];
        read.read_exact(&mut result).await?;
        if u32::from_be_bytes(result) != 0 {
            return Err(VncError::Protocol("Ошибка аутентификации VNC".into()));
        }
    }

    // ClientInit: shared = 1. Важно: не-shared зритель (shared=0)
    // вытесняет других — источник бага «один сотрудник за VNC» в 3.x.
    write.write_all(&[1]).await?;
    // ServerInit: width, height, pixel-format(16), name-length(4).
    let mut header = [0u8; 24];
    read.read_exact(&mut header).await?;
    let width = u16::from_be_bytes([header[0], header[1]]);
    let height = u16::from_be_bytes([header[2], header[3]]);
    let name_len = u32::from_be_bytes([header[20], header[21], header[22], header[23]]);
    if name_len as u64 > MAX_SERVER_TEXT {
        return Err(VncError::Protocol(
            "Сервер прислал слишком длинное имя рабочего стола".into(),
        ));
    }
    let mut name = vec![0u8; name_len as usize];
    read.read_exact(&mut name).await?;

    validate_size(width, height)?;
    let shared_depth = Arc::new(AtomicU8::new(depth.code()));
    let reader = RfbReader {
        stream: read,
        width,
        height,
        depth: shared_depth.clone(),
        framebuffer: vec![0; width as usize * height as usize * 4],
        palette: [[0; 3]; 256],
        recent: [0; 64],
        recent_pos: 0,
        rect_log: [(0, 0, 0, 0, 0); 8],
        rect_log_pos: 0,
    };
    let writer = RfbWriter {
        stream: write,
        width,
        height,
        depth: shared_depth,
    };
    Ok((reader, writer))
}

fn validate_size(width: u16, height: u16) -> Result<(), VncError> {
    if width == 0 || height == 0 {
        return Err(VncError::Protocol(format!(
            "Недопустимый размер рабочего стола VNC: {width}×{height}"
        )));
    }
    if (width as u64) * (height as u64) > MAX_FRAMEBUFFER_PIXELS {
        return Err(VncError::Protocol(format!(
            "Недопустимый размер рабочего стола VNC: {width}×{height}"
        )));
    }
    Ok(())
}

/// Читающая половина: разбор сообщений сервера и кадровый буфер.
/// Единственный владелец потока чтения — сообщения читаются атомарно.
pub struct RfbReader<R> {
    stream: R,
    pub width: u16,
    pub height: u16,
    /// Глубина декодирования — разделяется с писателем (меняется
    /// только на границе кадра, перед SetPixelFormat).
    depth: Arc<AtomicU8>,
    framebuffer: Vec<u8>,
    /// Палитра 8-битного режима: 256 × (R, G, B).
    palette: [[u8; 3]; 256],
    /// Кольцевой буфер последних байтов от сервера — для диагностики
    /// десинхронизации в сообщениях об ошибках протокола.
    recent: [u8; 64],
    recent_pos: usize,
    /// Последние заголовки прямоугольников (x, y, w, h, enc) — диагностика.
    rect_log: [(u16, u16, u16, u16, i32); 8],
    rect_log_pos: usize,
}

impl<R: AsyncRead + Unpin> RfbReader<R> {
    fn note(&mut self, data: &[u8]) {
        for &b in data.iter().rev() {
            self.recent[self.recent_pos] = b;
            self.recent_pos = (self.recent_pos + 1) % self.recent.len();
        }
    }

    fn recent_hex(&self) -> String {
        let mut out = String::new();
        for i in 0..self.recent.len() {
            let idx = (self.recent_pos + i) % self.recent.len();
            if i > 0 {
                out.push(' ');
            }
            out.push_str(&format!("{:02x}", self.recent[idx]));
        }
        out
    }

    fn rect_history(&self) -> String {
        (0..self.rect_log.len())
            .map(|i| {
                let (x, y, w, h, e) = self.rect_log[(self.rect_log_pos + i) % self.rect_log.len()];
                format!("{x},{y} {w}x{h} enc={e}")
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    async fn read_exact_tracked(&mut self, buf: &mut [u8]) -> Result<(), VncError> {
        self.stream.read_exact(buf).await?;
        self.note(buf);
        Ok(())
    }

    pub fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }

    pub fn depth(&self) -> Depth {
        Depth::from_code(self.depth.load(Ordering::SeqCst))
    }

    /// Прочитать одно сообщение сервера. None — внутреннее сообщение
    /// (colormap/cuttext), поглощённое без события.
    pub async fn read_event(&mut self) -> Result<Option<VncEvent>, VncError> {
        let mut message_type = [0u8; 1];
        match self.stream.read_exact(&mut message_type).await {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Ok(Some(VncEvent::Closed));
            }
            Err(err) => return Err(err.into()),
        }
        self.note(&message_type);
        match message_type[0] {
            0 => self.handle_update().await.map(Some),
            1 => self.handle_colormap().await.map(|_| None),
            2 => Ok(Some(VncEvent::Bell)), // Bell
            // ServerCutText: тип 3 у libvncserver (RFB 3.3), 6 — по поздним спекам.
            3 | 6 => self.handle_cut_text().await.map(|_| None),
            other => Err(VncError::Protocol(format!(
                "Неподдерживаемое сообщение RFB: {other}; история прямоугольников: [{}]; \
                 последние байты потока: {}",
                self.rect_history(),
                self.recent_hex()
            ))),
        }
    }

    async fn handle_update(&mut self) -> Result<VncEvent, VncError> {
        // Тип уже прочитан в read_event; осталось padding(1) + count(2).
        let mut header = [0u8; 3];
        self.read_exact_tracked(&mut header).await?;
        let count = u16::from_be_bytes([header[1], header[2]]);
        let mut patches: Vec<RectPatch> = Vec::new();

        for _ in 0..count {
            let mut rect = [0u8; 12];
            self.read_exact_tracked(&mut rect).await?;
            let x = u16::from_be_bytes([rect[0], rect[1]]);
            let y = u16::from_be_bytes([rect[2], rect[3]]);
            let width = u16::from_be_bytes([rect[4], rect[5]]);
            let height = u16::from_be_bytes([rect[6], rect[7]]);
            let encoding = i32::from_be_bytes([rect[8], rect[9], rect[10], rect[11]]);
            self.rect_log[self.rect_log_pos] = (x, y, width, height, encoding);
            self.rect_log_pos = (self.rect_log_pos + 1) % self.rect_log.len();

            match encoding {
                0 => {
                    // Raw.
                    if width == 0 || height == 0 {
                        continue;
                    }
                    let pixels = width as u64 * height as u64;
                    if pixels > MAX_FRAMEBUFFER_PIXELS {
                        return Err(VncError::Protocol(
                            "Сервер прислал слишком большой VNC-кадр".into(),
                        ));
                    }
                    let bytes = pixels * (self.depth().bpp() as u64 / 8);
                    let mut raw = vec![0u8; bytes as usize];
                    self.read_exact_tracked(&mut raw).await?;
                    let rgba = self.convert_raw(&raw, width, height);
                    self.blit(x, y, width, height, &rgba);
                    patches.push(RectPatch {
                        x,
                        y,
                        width,
                        height,
                        rgba,
                    });
                }
                1 => {
                    // CopyRect: копия области внутри кадра; копируем до
                    // перезаписи цели (перекрытия как в 3.x).
                    let mut source = [0u8; 4];
                    self.read_exact_tracked(&mut source).await?;
                    let sx = u16::from_be_bytes([source[0], source[1]]);
                    let sy = u16::from_be_bytes([source[2], source[3]]);
                    let rgba = self.apply_copy_rect(x, y, width, height, sx, sy);
                    patches.push(RectPatch {
                        x,
                        y,
                        width,
                        height,
                        rgba,
                    });
                }
                -223 => {
                    // DesktopSize: буфер переразмечается, содержимое — нули
                    // (следующий полный запрос зальёт кадр).
                    self.width = width;
                    self.height = height;
                    self.framebuffer = vec![0; width as usize * height as usize * 4];
                    return Ok(VncEvent::Resized { width, height });
                }
                other => {
                    return Err(VncError::Protocol(format!(
                        "Сервер прислал незапрошенное RFB-кодирование: {other} \
                         (прямоугольник {x},{y} {width}x{height}); история прямоугольников: [{}]; \
                         последние байты потока: {}",
                        self.rect_history(),
                        self.recent_hex()
                    )));
                }
            }
        }
        Ok(VncEvent::Frame { patches })
    }

    async fn handle_colormap(&mut self) -> Result<(), VncError> {
        let mut header = [0u8; 5];
        self.read_exact_tracked(&mut header).await?;
        let first = u16::from_be_bytes([header[1], header[2]]);
        let count = u16::from_be_bytes([header[3], header[4]]);
        let mut entries = vec![0u8; count as usize * 6];
        self.read_exact_tracked(&mut entries).await?;
        for (index, chunk) in entries.as_chunks::<6>().0.iter().enumerate() {
            let idx = first as usize + index;
            if idx < 256 {
                self.palette[idx] = [
                    (u16::from_be_bytes([chunk[0], chunk[1]]) >> 8) as u8,
                    (u16::from_be_bytes([chunk[2], chunk[3]]) >> 8) as u8,
                    (u16::from_be_bytes([chunk[4], chunk[5]]) >> 8) as u8,
                ];
            }
        }
        Ok(())
    }

    async fn handle_cut_text(&mut self) -> Result<(), VncError> {
        // type уже съеден read_event; остаётся pad(3) + length(4) = 7.
        let mut header = [0u8; 7];
        self.read_exact_tracked(&mut header).await?;
        let length = u32::from_be_bytes([header[3], header[4], header[5], header[6]]);
        if length as u64 > MAX_SERVER_TEXT {
            return Err(VncError::Protocol(
                "Сервер прислал слишком длинный текст буфера обмена".into(),
            ));
        }
        let mut discard = vec![0u8; length as usize];
        self.read_exact_tracked(&mut discard).await?;
        Ok(())
    }

    /// Raw-прямоугольник → RGBA-патч (формат rgba8888), без записи в кадр.
    fn convert_raw(&self, raw: &[u8], width: u16, height: u16) -> Vec<u8> {
        let pixels = width as usize * height as usize;
        let mut rgba = vec![0u8; pixels * 4];
        for index in 0..pixels {
            let (r, g, b) = match self.depth() {
                Depth::Bpp32 => {
                    // little-endian BGRX на проводе (пресет 3.x).
                    let base = index * 4;
                    (raw[base + 2], raw[base + 1], raw[base])
                }
                Depth::Bpp16 => {
                    let v = u16::from_le_bytes([raw[index * 2], raw[index * 2 + 1]]);
                    let r5 = ((v >> 11) & 0x1F) as u8;
                    let g6 = ((v >> 5) & 0x3F) as u8;
                    let b5 = (v & 0x1F) as u8;
                    // Битовая репликация: полный диапазон 0..255.
                    (
                        (r5 << 3) | (r5 >> 2),
                        (g6 << 2) | (g6 >> 4),
                        (b5 << 3) | (b5 >> 2),
                    )
                }
                Depth::Bpp8 => {
                    let entry = self.palette[raw[index] as usize];
                    (entry[0], entry[1], entry[2])
                }
            };
            let dst = index * 4;
            rgba[dst] = r;
            rgba[dst + 1] = g;
            rgba[dst + 2] = b;
            rgba[dst + 3] = 0xFF;
        }
        rgba
    }

    /// Вписать RGBA-патч в кадровый буфер (обрезка по границам кадра).
    fn blit(&mut self, x: u16, y: u16, width: u16, height: u16, rgba: &[u8]) {
        let fb_w = self.width as usize;
        let fb_h = self.height as usize;
        let stride = fb_w * 4;
        for row in 0..height as usize {
            let fy = y as usize + row;
            if fy >= fb_h {
                break;
            }
            for col in 0..width as usize {
                let fx = x as usize + col;
                if fx >= fb_w {
                    break;
                }
                let src = (row * width as usize + col) * 4;
                let dst = fy * stride + fx * 4;
                self.framebuffer[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
            }
        }
    }

    /// CopyRect: копия области внутри кадра; области могут перекрываться
    /// (копия в промежуточный буфер, 3.x). Возвращает RGBA-патч цели.
    fn apply_copy_rect(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        sx: u16,
        sy: u16,
    ) -> Vec<u8> {
        let fb_w = self.width as usize;
        let fb_h = self.height as usize;
        let stride = fb_w * 4;
        let mut source = Vec::with_capacity(width as usize * height as usize * 4);
        for row in 0..height as usize {
            let fy = sy as usize + row;
            if fy >= fb_h {
                break;
            }
            let start = fy * stride + sx as usize * 4;
            let end = start + width as usize * 4;
            source.extend_from_slice(&self.framebuffer[start.min(end)..end.min(stride)]);
        }
        let mut rgba = source;
        rgba.truncate(width as usize * height as usize * 4);
        self.blit(x, y, width, height, &rgba);
        rgba
    }
}

/// Пишущая половина: команды ввода и запросы кадров. Владелец записи —
/// один таск; write_all никогда не отменяется посреди (частичная запись
/// рвала бы кадрирование так же, как недочитанное чтение).
pub struct RfbWriter<W> {
    stream: W,
    width: u16,
    height: u16,
    /// Разделяемая глубина декодирования с reader'ом.
    depth: Arc<AtomicU8>,
}

impl<W: AsyncWrite + Unpin> RfbWriter<W> {
    pub async fn send_pixel_format(&mut self, depth: Depth) -> Result<(), VncError> {
        let mut message = [0u8; 20];
        message[0] = 0; // SetPixelFormat
        message[4..20].copy_from_slice(&depth.wire());
        self.stream.write_all(&message).await?;
        Ok(())
    }

    /// Анонс кодирований: CopyRect(1), Raw(0), DesktopSize(-223).
    pub async fn send_encodings(&mut self) -> Result<(), VncError> {
        let mut message = Vec::with_capacity(16);
        message.push(2); // SetEncodings
        message.push(0); // padding
        message.extend_from_slice(&3u16.to_be_bytes());
        for encoding in [1i32, 0, -223] {
            message.extend_from_slice(&encoding.to_be_bytes());
        }
        self.stream.write_all(&message).await?;
        Ok(())
    }

    pub async fn request_update(&mut self, incremental: bool) -> Result<(), VncError> {
        let mut message = [0u8; 10];
        message[0] = 3; // FramebufferUpdateRequest
        message[1] = u8::from(incremental);
        message[6..8].copy_from_slice(&self.width.to_be_bytes());
        message[8..10].copy_from_slice(&self.height.to_be_bytes());
        self.stream.write_all(&message).await?;
        Ok(())
    }

    /// PointerEvent: координаты ограничены кадром (3.x), маска кнопок
    /// уже содержит колесо (бит 4/5).
    pub async fn send_pointer(&mut self, x: u16, y: u16, mask: u8) -> Result<(), VncError> {
        let x = x.min(self.width.saturating_sub(1));
        let y = y.min(self.height.saturating_sub(1));
        let mut message = [0u8; 6];
        message[0] = 5; // PointerEvent
        message[1] = mask;
        message[2..4].copy_from_slice(&x.to_be_bytes());
        message[4..6].copy_from_slice(&y.to_be_bytes());
        self.stream.write_all(&message).await?;
        Ok(())
    }

    /// KeyEvent: keysym уже вычислен вызывающей стороной.
    pub async fn send_key(&mut self, down: bool, keysym: u32) -> Result<(), VncError> {
        let mut message = [0u8; 8];
        message[0] = 4; // KeyEvent
        message[1] = u8::from(down);
        message[4..8].copy_from_slice(&keysym.to_be_bytes());
        self.stream.write_all(&message).await?;
        Ok(())
    }

    /// Сменить глубину: сначала разделяемое состояние декодирования
    /// (на границе кадра встречных данных нет), затем SetPixelFormat
    /// и полный запрос.
    pub async fn set_depth(&mut self, depth: Depth) -> Result<(), VncError> {
        self.depth.store(depth.code(), Ordering::SeqCst);
        self.send_pixel_format(depth).await?;
        self.request_update(false).await
    }
}

/// Совместимая обёртка для тестов: reader + writer над одним TcpStream.
pub struct RfbClient {
    reader: RfbReader<ReadHalfTcp>,
    writer: RfbWriter<WriteHalfTcp>,
    pub width: u16,
    pub height: u16,
}

impl RfbClient {
    /// Подключиться и пройти рукопожатие (RFB 3.x, security None).
    pub async fn connect(
        host: &str,
        port: u16,
        depth: Depth,
        timeout: Duration,
    ) -> Result<Self, VncError> {
        let stream = tokio::time::timeout(timeout, TcpStream::connect((host, port)))
            .await
            .map_err(|_| VncError::Protocol("таймаут подключения к VNC".into()))?
            .map_err(VncError::Connect)?;
        Self::handshake(stream, depth).await
    }

    /// Рукопожатие над уже открытым потоком (для мок-тестов).
    pub async fn handshake(stream: TcpStream, depth: Depth) -> Result<Self, VncError> {
        let (read, write) = stream.into_split();
        let (reader, writer) = handshake(read, write, depth).await?;
        let width = reader.width;
        let height = reader.height;
        Ok(Self {
            reader,
            writer,
            width,
            height,
        })
    }

    /// Разделить на независимые половины (для сессии с двумя тасками).
    pub fn into_parts(self) -> (RfbReader<ReadHalfTcp>, RfbWriter<WriteHalfTcp>) {
        (self.reader, self.writer)
    }

    pub fn framebuffer(&self) -> &[u8] {
        self.reader.framebuffer()
    }

    pub async fn read_event(&mut self) -> Result<Option<VncEvent>, VncError> {
        self.reader.read_event().await
    }

    pub async fn send_pointer(&mut self, x: u16, y: u16, mask: u8) -> Result<(), VncError> {
        self.writer.send_pointer(x, y, mask).await
    }

    pub async fn send_key(&mut self, down: bool, keysym: u32) -> Result<(), VncError> {
        self.writer.send_key(down, keysym).await
    }

    pub async fn send_pixel_format(&mut self) -> Result<(), VncError> {
        let depth = self.reader.depth();
        self.writer.send_pixel_format(depth).await
    }

    pub async fn send_encodings(&mut self) -> Result<(), VncError> {
        self.writer.send_encodings().await
    }

    pub async fn request_update(&mut self, incremental: bool) -> Result<(), VncError> {
        self.writer.request_update(incremental).await
    }

    pub async fn set_depth(&mut self, depth: Depth) -> Result<(), VncError> {
        self.writer.set_depth(depth).await
    }
}
