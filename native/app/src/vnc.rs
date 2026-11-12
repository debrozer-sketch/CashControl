//! VNC-сервис вкладки: команда x11vnc (паритет _x11vnc_cmd из
//! src/cashcontrol/builtin/vnc/vnc_protocol.py), маппинг глубины и
//! keysym для Slint-событий.

use std::sync::Arc;

use cc_core::vnc::{self, Depth, RectPatch, VncError, VncEvent};
pub use cc_core::vnc::Cmd;
use cc_ssh::session::AutoTrustGate;
use cc_ssh::SshSession;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// Событие VNC-потока для UI.
pub enum VncUiEvent {
    Connected { width: u16, height: u16 },
    Frame { w: u16, h: u16, rgba: Arc<Vec<u8>> },
    State(String, String),
    Closed,
}

/// Наложить патчи RFB на RGBA-буфер кадра. Выход за край — клипается.
pub fn apply_patches(buf: &mut Vec<u8>, w: u16, h: u16, patches: &[RectPatch]) {
    for p in patches {
        let pw = p.width.min(w.saturating_sub(p.x));
        let ph = p.height.min(h.saturating_sub(p.y));
        for row in 0..ph {
            let src = ((p.y + row) as usize * p.width as usize) * 4;
            let dst = ((p.y + row) as usize * w as usize + p.x as usize) * 4;
            let n = pw as usize * 4;
            if p.rgba.len() >= src + n && buf.len() >= dst + n {
                buf[dst..dst + n].copy_from_slice(&p.rgba[src..src + n]);
            }
        }
    }
}

struct VncIo {
    events: std::sync::mpsc::Sender<VncUiEvent>,
}

impl VncIo {
    fn send(&self, ev: VncUiEvent) {
        let _ = self.events.send(ev);
    }
}

/// Запустить VNC-сервис вкладки: SSH-подъём x11vnc + RFB-насос кадров.
/// Возвращает (команды, события в UI, стоп). Все каналы неблокирующие.
pub fn spawn_vnc(
    host: String,
    vnc_port: u16,
    ssh_cfg: crate::config::ConnectionSettings,
    passwords: Vec<String>,
    depth_code: i32,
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
            rt.block_on(run_session(
                host,
                vnc_port,
                ssh_cfg,
                passwords,
                depth_code,
                VncIo { events: ev_tx },
                &mut cmd_rx,
                &mut stop_rx,
            ));
        })
        .expect("spawn vnc thread");

    (cmd_tx, ev_rx, stop_tx)
}

async fn run_session(
    host: String,
    vnc_port: u16,
    ssh_cfg: crate::config::ConnectionSettings,
    passwords: Vec<String>,
    depth_code: i32,
    io: VncIo,
    cmd_rx: &mut UnboundedReceiver<Cmd>,
    stop_rx: &mut UnboundedReceiver<()>,
) {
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
        Arc::new(AutoTrustGate),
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
    match ssh.exec(&x11vnc_cmd(vnc_port), Some(Duration::from_secs(10))).await {
        Ok(r) if r.exit_code == 0 => {}
        Ok(r) => {
            let _ = r;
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
    let mut handle = match vnc::spawn(&host, vnc_port, depth_from_code(depth_code)).await {
        Ok(h) => h,
        Err(e) => {
            io.send(VncUiEvent::State("error".into(), format!("VNC: {e}")));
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
                io.send(VncUiEvent::State("error".into(), "VNC: ошибка протокола".into()));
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
         -noxdamage -noxrecord -noxfixes -nojumpscroll 2>&1 | head -5; \
         sleep 0.7;"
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
        "\r" | "\n" => 0xFF0D,      // Return
        "\u{8}" => 0xFF08,          // BackSpace
        "\t" => 0xFF09,             // Tab
        "\u{1b}" => 0xFF1B,         // Escape
        "\u{7f}" => 0xFFFF,         // Delete
        "\u{1b}[A" => 0xFF52,       // Up
        "\u{1b}[B" => 0xFF54,       // Down
        "\u{1b}[C" => 0xFF53,       // Right
        "\u{1b}[D" => 0xFF51,       // Left
        "\u{1b}[H" => 0xFF50,       // Home
        "\u{1b}[F" => 0xFF57,       // End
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
