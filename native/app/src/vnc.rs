//! VNC-сервис вкладки: команда x11vnc (паритет _x11vnc_cmd из
//! src/cashcontrol/builtin/vnc/vnc_protocol.py), маппинг глубины и
//! keysym для Slint-событий.

use std::sync::Arc;

pub use cc_core::vnc::Cmd;
use cc_core::vnc::{self, Depth, RectPatch, VncError, VncEvent};
use cc_ssh::{GateVerdict, HostKeyDecision, HostKeyGate, SshSession};

use crate::session::needs_hostkey_prompt;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// Событие VNC-потока для UI.
pub enum VncUiEvent {
    Connected {
        width: u16,
        height: u16,
    },
    Frame {
        w: u16,
        h: u16,
        rgba: Arc<Vec<u8>>,
    },
    State(String, String),
    HostKey {
        decision: HostKeyDecision,
        fingerprint: String,
        reply: std::sync::mpsc::Sender<bool>,
    },
    Closed,
}

/// Наложить патчи RFB на RGBA-буфер кадра. Выход за край — клипается.
pub fn apply_patches(buf: &mut [u8], w: u16, h: u16, patches: &[RectPatch]) {
    for p in patches {
        let pw = p.width.min(w.saturating_sub(p.x));
        let ph = p.height.min(h.saturating_sub(p.y));
        for row in 0..ph {
            // src — ЛОКАЛЬНЫЕ координаты патча (без p.y!): p.y в src
            // ломал длину и молча пропускал копирование любого патча
            // с y>0 — картинка замирала на последнем полном кадре.
            let src = row as usize * p.width as usize * 4;
            let dst = ((p.y + row) as usize * w as usize + p.x as usize) * 4;
            let n = pw as usize * 4;
            if p.rgba.len() >= src + n && buf.len() >= dst + n {
                buf[dst..dst + n].copy_from_slice(&p.rgba[src..src + n]);
            }
        }
    }
}

#[derive(Clone)]
struct VncIo {
    events: std::sync::mpsc::Sender<VncUiEvent>,
}

struct VncGate {
    io: VncIo,
    confirm_first_key: bool,
}

#[async_trait::async_trait]
impl HostKeyGate for VncGate {
    async fn decide(
        &self,
        decision: HostKeyDecision,
        _expected: Option<String>,
        _algorithm: String,
        _bits: u32,
        fingerprint: String,
    ) -> GateVerdict {
        if !needs_hostkey_prompt(decision.clone(), self.confirm_first_key) {
            return GateVerdict::Accept;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.io.send(VncUiEvent::HostKey {
            decision,
            fingerprint,
            reply: tx,
        });
        match tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(180))).await {
            Ok(Ok(true)) => GateVerdict::Accept,
            Ok(Ok(false)) => GateVerdict::Reject,
            _ => GateVerdict::Reject,
        }
    }
}

impl VncIo {
    fn send(&self, ev: VncUiEvent) {
        let _ = self.events.send(ev);
    }
}

struct VncSessionArgs<'a> {
    host: String,
    vnc_port: u16,
    ssh_cfg: crate::config::ConnectionSettings,
    passwords: Vec<String>,
    depth_code: i32,
    start_server: bool,
    confirm_first_key: bool,
    io: VncIo,
    cmd_rx: &'a mut UnboundedReceiver<Cmd>,
    stop_rx: &'a mut UnboundedReceiver<()>,
}

struct ExternalRunArgs<'a> {
    exe: std::path::PathBuf,
    host: String,
    vnc_port: u16,
    cfg: crate::config::ConnectionSettings,
    passwords: Vec<String>,
    start_server: bool,
    confirm_first_key: bool,
    io: &'a VncIo,
    stop_rx: &'a mut UnboundedReceiver<()>,
}

/// Запустить VNC-сервис вкладки: SSH-подъём x11vnc + RFB-насос кадров.
/// Возвращает (команды, события в UI, стоп). Все каналы неблокирующие.
pub fn spawn_vnc(
    host: String,
    vnc_port: u16,
    ssh_cfg: crate::config::ConnectionSettings,
    passwords: Vec<String>,
    depth_code: i32,
    start_server: bool,
    confirm_first_key: bool,
) -> (
    UnboundedSender<Cmd>,
    std::sync::mpsc::Receiver<VncUiEvent>,
    UnboundedSender<()>,
) {
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<Cmd>();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<VncUiEvent>();
    let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel::<()>();

    std::thread::Builder::new()
        .name(format!("cc-app-vnc:{host}"))
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("vnc runtime");
            rt.block_on(run_session(VncSessionArgs {
                host,
                vnc_port,
                ssh_cfg,
                passwords,
                depth_code,
                start_server,
                confirm_first_key,
                io: VncIo { events: ev_tx },
                cmd_rx: &mut cmd_rx,
                stop_rx: &mut stop_rx,
            }));
        })
        .expect("spawn vnc thread");

    (cmd_tx, ev_rx, stop_tx)
}

async fn run_session(args: VncSessionArgs<'_>) {
    let VncSessionArgs {
        host,
        vnc_port,
        ssh_cfg,
        passwords,
        depth_code,
        start_server,
        confirm_first_key,
        io,
        cmd_rx,
        stop_rx,
    } = args;
    io.send(VncUiEvent::State(
        "connecting".into(),
        "Поднимаем x11vnc…".into(),
    ));

    // 1) Своя короткая SSH-сессия: поднять x11vnc.
    let (events, _ev_rx) = cc_ssh::EventBus::new(1);
    let ssh = SshSession::new(
        host.clone(),
        ssh_cfg.ssh_port,
        ssh_cfg.ssh_login.clone(),
        passwords,
        crate::paths::known_hosts_file(),
        Arc::new(VncGate {
            io: io.clone(),
            confirm_first_key,
        }),
        events,
        Duration::from_secs_f64(ssh_cfg.connect_timeout.max(1.0)),
        Duration::from_secs(10),
        2,
        Some(Duration::from_secs(15)),
        3,
        Duration::from_millis(300),
    );
    match ssh.connect().await {
        Ok(_) => {}
        Err(e) => {
            io.send(VncUiEvent::State("error".into(), format!("SSH: {e}")));
            io.send(VncUiEvent::Closed);
            return;
        }
    }
    // Если сервер уже поднят другой нашей сессией — не перезапускаем
    // (killall оборвёт живого клиента), встроенный просто подключится.
    let server_cmd = if start_server {
        x11vnc_cmd(vnc_port)
    } else {
        "true".to_string()
    };
    match ssh.exec(&server_cmd, Some(Duration::from_secs(10))).await {
        Ok(r) if r.exit_code == 0 => {}
        Ok(_) => {
            io.send(VncUiEvent::State(
                "error".into(),
                "x11vnc не запущен (нет на кассе?)".into(),
            ));
            io.send(VncUiEvent::Closed);
            return;
        }
        Err(e) => {
            io.send(VncUiEvent::State("error".into(), format!("SSH: {e}")));
            io.send(VncUiEvent::Closed);
            return;
        }
    }
    drop(ssh); // SSH-канал больше не нужен, RFB — прямое соединение.

    // 2) RFB-сессия ядра.
    let mut handle = None;
    let mut last_err = String::new();
    for _ in 0..10 {
        match vnc::spawn(&host, vnc_port, depth_from_code(depth_code)).await {
            Ok(h) => {
                handle = Some(h);
                break;
            }
            Err(e) => {
                last_err = format!("{e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
    let mut handle = match handle {
        Some(h) => h,
        None => {
            io.send(VncUiEvent::State(
                "error".into(),
                format!("VNC: {last_err}"),
            ));
            io.send(VncUiEvent::Closed);
            return;
        }
    };
    io.send(VncUiEvent::State("connected".into(), String::new()));

    let mut buf: Vec<u8> = Vec::new();
    let (mut fw, mut fh) = (0u16, 0u16);
    loop {
        let ev = tokio::select! {
            ev = handle.next_event() => ev,
            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    Cmd::Close => break,
                    other => {
                        let _ = handle.command(other).await;
                        continue;
                    }
                }
            }
            Some(_) = stop_rx.recv() => break,
            else => break,
        };
        match ev {
            Some(Ok(VncEvent::Connected { width, height })) => {
                fw = width;
                fh = height;
                buf = vec![0; width as usize * height as usize * 4];
                io.send(VncUiEvent::Connected { width, height });
            }
            Some(Ok(VncEvent::Resized { width, height })) => {
                fw = width;
                fh = height;
                buf = vec![0; width as usize * height as usize * 4];
                io.send(VncUiEvent::Connected { width, height });
            }
            Some(Ok(VncEvent::Frame { patches })) => {
                apply_patches(&mut buf, fw, fh, &patches);
                io.send(VncUiEvent::Frame {
                    w: fw,
                    h: fh,
                    rgba: Arc::new(buf.clone()),
                });
            }
            Some(Ok(VncEvent::Bell)) => {}
            Some(Ok(VncEvent::Closed)) | None => break,
            Some(Err(VncError::Io(e))) => {
                io.send(VncUiEvent::State("error".into(), format!("VNC: {e}")));
                break;
            }
            Some(Err(_)) => {
                io.send(VncUiEvent::State(
                    "error".into(),
                    "VNC: ошибка протокола".into(),
                ));
                break;
            }
        }
    }
    let _ = handle.command(Cmd::Close).await;
    io.send(VncUiEvent::Closed);
}

use std::time::Duration;

/// Команда запуска x11vnc на порту. Порт подставляется: и встроенный
/// просмотр, и внешний клиент идут на один порт. Паритет python.
pub fn x11vnc_cmd(port: u16) -> String {
    format!(
        "X11VNC=$(which x11vnc 2>/dev/null \
         || ls /usr/local/bin/x11vnc /usr/bin/x11vnc 2>/dev/null | head -1); \
         [ -z \"$X11VNC\" ] && exit 1; \
         DISP=$(w -h 2>/dev/null | awk '{{print $3}}' | grep -m1 ^: || echo :0); \
         sudo killall x11vnc 2>/dev/null; sleep 0.3; \
         nohup \"$X11VNC\" -display \"$DISP\" -forever -shared -bg \
         -listen 0.0.0.0 -rfbport {port} -nopw \
         </dev/null >/dev/null 2>&1 &"
    )
}

/// Код кнопки глубины UI → формат ядра.
pub fn depth_from_code(code: i32) -> Depth {
    match code {
        0 => Depth::Bpp8,
        1 => Depth::Bpp16,
        _ => Depth::Bpp32,
    }
}

/// Slint KeyEvent.text → X keysym. Базовый набор: latin-1 и служебные.
pub fn keysym_for(text: &str) -> u32 {
    match text {
        "\r" | "\n" => 0xFF0D, // Return
        "\u{8}" => 0xFF08,     // BackSpace
        "\t" => 0xFF09,        // Tab
        "\u{1b}" => 0xFF1B,    // Escape
        "\u{7f}" => 0xFFFF,    // Delete
        "\u{1b}[A" => 0xFF52,  // Up
        "\u{1b}[B" => 0xFF54,  // Down
        "\u{1b}[C" => 0xFF53,  // Right
        "\u{1b}[D" => 0xFF51,  // Left
        "\u{1b}[H" => 0xFF50,  // Home
        "\u{1b}[F" => 0xFF57,  // End
        other => {
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => {
                    let code = c as u32;
                    if (0x20..=0xFF).contains(&code) {
                        code
                    } else if code > 0xFF {
                        0x0100_0000 | code
                    } else {
                        0
                    }
                }
                _ => 0,
            }
        }
    }
}

/// Внешний клиент VNC: настроенный путь (programs.vnc_client_path) или
/// поиск в soft/ (vncviewer_new, vncviewer; case-insensitive, ± .exe).
/// Паритет open_client из vnc_preview.py.
pub fn resolve_vnc_client() -> Option<std::path::PathBuf> {
    let explicit = crate::config::load()
        .programs
        .vnc_client_path
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file());
    if explicit.is_some() {
        return explicit;
    }
    let dir = crate::paths::soft_dir();
    let mut found: Option<std::path::PathBuf> = None;
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let stem = name.trim_end_matches(".exe");
            if stem == "vncviewer_new" || stem == "vncviewer" {
                found = Some(entry.path());
                if stem == "vncviewer_new" {
                    break;
                }
            }
        }
    }
    found
}

/// Внешний клиент: поднять x11vnc на кассе, запустить exe ip:port.
/// Отдельный от run_session поток: без встроенного RFB-насоса.
/// Close/stop убивают процесс клиента.
pub fn spawn_vnc_external(
    exe: std::path::PathBuf,
    host: String,
    vnc_port: u16,
    ssh_cfg: crate::config::ConnectionSettings,
    passwords: Vec<String>,
    start_server: bool,
    confirm_first_key: bool,
) -> (
    UnboundedSender<Cmd>,
    std::sync::mpsc::Receiver<VncUiEvent>,
    UnboundedSender<()>,
) {
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel::<Cmd>();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<VncUiEvent>();
    let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let io = VncIo { events: ev_tx };
    let cfg = ssh_cfg.clone();
    std::thread::Builder::new()
        .name(format!("cc-app-vnc-ext:{host}"))
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio rt")
                .block_on(external_run(ExternalRunArgs {
                    exe,
                    host,
                    vnc_port,
                    cfg,
                    passwords,
                    start_server,
                    confirm_first_key,
                    io: &io,
                    stop_rx: &mut stop_rx,
                }));
        })
        .expect("spawn vnc external thread");
    (cmd_tx, ev_rx, stop_tx)
}

async fn external_run(args: ExternalRunArgs<'_>) {
    let ExternalRunArgs {
        exe,
        host,
        vnc_port,
        cfg,
        passwords,
        start_server,
        confirm_first_key,
        io,
        stop_rx,
    } = args;
    // Паритет python _ensure_x11vnc: если встроенный просмотр уже в
    // сессии — сервер на кассе наш, перезапуск оборвёт картинку.
    if !start_server {
        return spawn_client_only(exe, host, vnc_port, io, stop_rx).await;
    }
    io.send(VncUiEvent::State(
        "connecting".into(),
        "Поднимаем x11vnc…".into(),
    ));
    let (events, _ev_rx) = cc_ssh::EventBus::new(1);
    let ssh = SshSession::new(
        host.clone(),
        cfg.ssh_port,
        cfg.ssh_login.clone(),
        passwords,
        crate::paths::known_hosts_file(),
        Arc::new(VncGate {
            io: io.clone(),
            confirm_first_key,
        }),
        events,
        Duration::from_secs_f64(cfg.connect_timeout.max(1.0)),
        Duration::from_secs(10),
        2,
        Some(Duration::from_secs(15)),
        3,
        Duration::from_millis(300),
    );
    if let Err(e) = ssh.connect().await {
        crate::vnc::dbg_log(&format!("[vnc-ext] ssh connect error: {e}"));
        io.send(VncUiEvent::State("error".into(), format!("SSH: {e}")));
        io.send(VncUiEvent::Closed);
        return;
    }
    if let Err(e) = ssh
        .exec(&x11vnc_cmd(vnc_port), Some(Duration::from_secs(10)))
        .await
    {
        crate::vnc::dbg_log(&format!("[vnc-ext] x11vnc exec error: {e}"));
        io.send(VncUiEvent::State("error".into(), format!("SSH: {e}")));
        io.send(VncUiEvent::Closed);
        return;
    }
    // Ждать, пока сервер начнёт слушать: клиент, запущенный сразу, не
    // подключится. Поллинг через SSH, паритет _port_listening из python.
    let check = format!("netstat -ltn 2>/dev/null | grep -q ':{vnc_port} '");
    let mut ready = false;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        match ssh.exec(&check, Some(Duration::from_secs(5))).await {
            Ok(r) if r.ok() => {
                ready = true;
                break;
            }
            _ => {}
        }
    }
    drop(ssh);
    if !ready {
        crate::vnc::dbg_log("[vnc-ext] server not listening after 15s");
        io.send(VncUiEvent::State(
            "error".into(),
            "x11vnc не начал слушать порт".into(),
        ));
        io.send(VncUiEvent::Closed);
        return;
    }

    // x11vnc после открытия порта ещё несколько секунд инициализирует fb.
    tokio::time::sleep(Duration::from_secs(5)).await;
    spawn_client_only(exe, host, vnc_port, io, stop_rx).await;
    io.send(VncUiEvent::Closed);
}

async fn spawn_client_only(
    exe: std::path::PathBuf,
    host: String,
    vnc_port: u16,
    io: &VncIo,
    stop_rx: &mut UnboundedReceiver<()>,
) {
    io.send(VncUiEvent::State(
        "connecting".into(),
        "Запускаем внешний клиент…".into(),
    ));
    let vnc_cfg = crate::config::load();
    let preview = vnc_cfg.vnc_preview;
    let addr = format!("{host}:{vnc_port}");
    // Свежий x11vnc отдаёт экран не сразу: подключившийся раньше клиент
    // штатно выходит (exit 0). Одна повторная попытка покрывает паузу.
    for attempt in 0..2 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        let child = std::process::Command::new(&exe)
            .arg(&addr)
            .arg(format!("-Quality={}", preview.quality))
            .arg(format!("-ColorLevel={}", preview.color_level))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        let mut c = match child {
            Ok(c) => c,
            Err(e) => {
                io.send(VncUiEvent::State(
                    "error".into(),
                    format!("Не удалось открыть VNC клиент: {e}"),
                ));
                return;
            }
        };
        let pid = c.id();
        io.send(VncUiEvent::State("connected".into(), String::new()));
        // Ждём закрытия вкладки/отключения; ранний штатный выход клиента —
        // повод для повторной попытки.
        let mut early_exit = false;
        loop {
            if let Ok(Some(st)) = c.try_wait() {
                crate::vnc::dbg_log(&format!("[vnc-ext] client {pid} exited: {st}"));
                early_exit = attempt == 0;
                break;
            }
            match tokio::time::timeout(Duration::from_millis(500), stop_rx.recv()).await {
                Ok(Some(_)) | Ok(None) => break,
                Err(_) => continue,
            }
        }
        if !early_exit {
            let _ = c.kill();
            return;
        }
    }
}

/// Диагностический лог в файл (stderr через pwsh redirect буферизуется).
pub fn dbg_log(msg: &str) {
    use std::io::Write;
    let path = std::env::temp_dir().join("cc-app-dbg.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let _ = writeln!(f, "[{now:.3}] {msg}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_x11vnc_cmd_parts() {
        let c = x11vnc_cmd(5900);
        assert!(c.contains("-rfbport 5900"));
        assert!(c.contains("killall x11vnc"));
        assert!(c.contains("nohup"));
        assert!(c.contains("-nopw"));
        assert!(c.contains("-forever"));
    }

    #[test]
    fn test_depth_mapping() {
        assert!(matches!(depth_from_code(0), Depth::Bpp8));
        assert!(matches!(depth_from_code(1), Depth::Bpp16));
        assert!(matches!(depth_from_code(2), Depth::Bpp32));
        assert!(matches!(depth_from_code(9), Depth::Bpp32));
    }

    #[test]
    fn test_apply_patches() {
        let mut buf = vec![0u8; 4 * 2 * 4];
        apply_patches(
            &mut buf,
            4,
            2,
            &[RectPatch {
                x: 1,
                y: 0,
                width: 1,
                height: 1,
                rgba: vec![1, 2, 3, 4],
            }],
        );
        assert_eq!(&buf[4..8], &[1, 2, 3, 4]);
        // Патч за правым краем — клипается, паники нет.
        apply_patches(
            &mut buf,
            4,
            2,
            &[RectPatch {
                x: 3,
                y: 0,
                width: 5,
                height: 2,
                rgba: vec![9; 5 * 2 * 4],
            }],
        );
        // Строка 1, колонка 0 — не затронута (клип по x).
        assert_eq!(&buf[16..20], &[0, 0, 0, 0]);
    }

    #[test]
    // Регрессия: src патча — ЛОКАЛЬНЫЕ координаты; p.y в src ломал
    // длину и молча пропускал копирование патчей с y>0.
    fn test_apply_patches_nonzero_y() {
        // Буфер 2x2; патч 1x2 в (0,1).
        let mut buf = vec![0u8; 2 * 2 * 4];
        apply_patches(
            &mut buf,
            2,
            2,
            &[RectPatch {
                x: 0,
                y: 1,
                width: 1,
                height: 2,
                rgba: vec![7, 8, 9, 255, 5, 6, 7, 8],
            }],
        );
        // Нижняя строка, колонка 0 — первый пиксель патча.
        assert_eq!(&buf[8..12], &[7, 8, 9, 255]);
        // Клип по высоте: второй пиксель патча за кадром, колонка 1 не тронута.
        assert_eq!(&buf[12..16], &[0, 0, 0, 0]);
    }

    #[test]
    fn test_keysym_basic() {
        assert_eq!(keysym_for("a"), 0x61);
        assert_eq!(keysym_for("A"), 0x41);
        assert_eq!(keysym_for("5"), 0x35);
        assert_eq!(keysym_for("\r"), 0xFF0D);
        assert_eq!(keysym_for("\n"), 0xFF0D);
        assert_eq!(keysym_for("\u{8}"), 0xFF08);
        assert_eq!(keysym_for("\t"), 0xFF09);
        assert_eq!(keysym_for("\u{1b}"), 0xFF1B);
        assert_eq!(keysym_for("\u{1b}[A"), 0xFF52);
        // Символы вне latin-1 — с флагом 0x01000000 (паритет python).
        assert_eq!(keysym_for("ё"), 0x0100_0000 | 0x451);
        assert_eq!(keysym_for(""), 0);
        assert_eq!(keysym_for("ab"), 0);
    }
}
