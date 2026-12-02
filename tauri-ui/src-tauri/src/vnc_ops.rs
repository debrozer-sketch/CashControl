use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cc_core::vnc::{self, Cmd, Depth, RectPatch, VncEvent};
use serde::Serialize;
use tauri::ipc::Response;
use tokio::sync::mpsc;

#[derive(Default)]
struct FrameBuffer {
    width: u16,
    height: u16,
    rgba: Vec<u8>,
    pending_patches: Vec<RectPatch>,
    full_dirty: bool,
    dirty: bool,
    connected: bool,
    closed: bool,
    error: Option<String>,
}

struct VncSessionEntry {
    cmds: mpsc::Sender<Cmd>,
    fb: Arc<Mutex<FrameBuffer>>,
}

static VNC_SESSIONS: Mutex<Option<HashMap<String, VncSessionEntry>>> = Mutex::new(None);

fn with_sessions<R>(f: impl FnOnce(&mut HashMap<String, VncSessionEntry>) -> R) -> R {
    let mut guard = VNC_SESSIONS.lock().expect("vnc sessions mutex");
    let map = guard.get_or_insert_with(HashMap::new);
    f(map)
}

fn map_depth(bits: u8) -> Depth {
    match bits {
        8 => Depth::Bpp8,
        16 => Depth::Bpp16,
        _ => Depth::Bpp32,
    }
}

fn x11vnc_cmd(port: u16) -> String {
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

fn apply_patches(buf: &mut [u8], w: u16, h: u16, patches: &[RectPatch]) {
    let w_usize = w as usize;
    let dst_stride = w_usize * 4;

    for p in patches {
        let pw = p.width.min(w.saturating_sub(p.x));
        let ph = p.height.min(h.saturating_sub(p.y));
        if pw == 0 || ph == 0 {
            continue;
        }
        let row_bytes = pw as usize * 4;
        let src_stride = p.width as usize * 4;
        let dst_start = (p.y as usize * w_usize + p.x as usize) * 4;
        let Some(min_buf) = dst_start.checked_add(row_bytes) else { continue };
        if p.rgba.len() < row_bytes || buf.len() < min_buf {
            continue;
        }
        let max_src_rows = (p.rgba.len() - row_bytes) / src_stride + 1;
        let max_dst_rows = (buf.len() - min_buf) / dst_stride + 1;
        let rows = (ph as usize).min(max_src_rows).min(max_dst_rows);

        if rows == 1 || (src_stride == row_bytes && dst_stride == row_bytes) {
            let total = rows * row_bytes;
            buf[dst_start..dst_start + total].copy_from_slice(&p.rgba[..total]);
            continue;
        }
        let bulk_rows = rows - 1;
        let src_bulk = &p.rgba[..bulk_rows * src_stride];
        let dst_bulk = &mut buf[dst_start..dst_start + bulk_rows * dst_stride];
        for (dst_row, src_row) in dst_bulk.chunks_exact_mut(dst_stride).zip(src_bulk.chunks_exact(src_stride)) {
            dst_row[..row_bytes].copy_from_slice(&src_row[..row_bytes]);
        }
        let last_src = bulk_rows * src_stride;
        let last_dst = dst_start + bulk_rows * dst_stride;
        buf[last_dst..last_dst + row_bytes].copy_from_slice(&p.rgba[last_src..last_src + row_bytes]);
    }
}

#[derive(Serialize)]
pub struct VncStateDto {
    pub connected: bool,
    pub closed: bool,
    pub width: u16,
    pub height: u16,
    pub error: Option<String>,
}

pub async fn ensure_x11vnc(ip: &str, port: u16, data_dir: &Path) -> Result<(), String> {
    let ssh = crate::cash_ops::connect_ssh(ip, data_dir).await?;
    let cmd = x11vnc_cmd(port);
    let exec_res = ssh.exec(&cmd, Some(Duration::from_secs(10))).await;
    ssh.disconnect().await;
    match exec_res {
        Ok(r) if r.exit_code == 0 => Ok(()),
        Ok(_) => Err("x11vnc не запущен (нет на кассе?)".into()),
        Err(e) => Err(format!("SSH при запуске x11vnc: {e}")),
    }
}

pub async fn connect(ip: String, port: u16, depth_bits: u8, data_dir: &Path) -> Result<(), String> {
    disconnect(&ip).await;

    // 1) Поднимаем x11vnc на кассе по SSH (как в native/app/src/vnc.rs)
    ensure_x11vnc(&ip, port, data_dir).await?;

    // 2) Подключаемся к RFB (с ретраями, пока x11vnc слушает порт)
    let mut handle = None;
    let mut last_err = String::new();
    for _ in 0..10 {
        match vnc::spawn(&ip, port, map_depth(depth_bits)).await {
            Ok(h) => {
                handle = Some(h);
                break;
            }
            Err(e) => {
                last_err = format!("{e}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
    let mut handle = handle.ok_or_else(|| format!("VNC: {last_err}"))?;

    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Cmd>(32);
    let fb = Arc::new(Mutex::new(FrameBuffer::default()));
    let fb_task = fb.clone();

    with_sessions(|map| {
        map.insert(ip.clone(), VncSessionEntry { cmds: cmd_tx, fb });
    });

    tokio::spawn(async move {
        loop {
            tokio::select! {
                ev = handle.next_event() => {
                    match ev {
                        Some(Ok(VncEvent::Connected { width, height }))
                        | Some(Ok(VncEvent::Resized { width, height })) => {
                            let mut g = fb_task.lock().expect("fb lock");
                            g.width = width;
                            g.height = height;
                            g.rgba.resize(width as usize * height as usize * 4, 0);
                            g.connected = true;
                            g.closed = false;
                            g.full_dirty = true;
                            g.pending_patches.clear();
                            g.dirty = true;
                        }
                        Some(Ok(VncEvent::Frame { patches })) => {
                            let mut g = fb_task.lock().expect("fb lock");
                            let w = g.width;
                            let h = g.height;
                            apply_patches(&mut g.rgba, w, h, &patches);
                            if !g.full_dirty {
                                if g.pending_patches.len() + patches.len() > 64 {
                                    g.full_dirty = true;
                                    g.pending_patches.clear();
                                } else {
                                    g.pending_patches.extend(patches);
                                }
                            }
                            g.dirty = true;
                        }
                        Some(Ok(VncEvent::Bell)) => {}
                        Some(Ok(VncEvent::Closed)) | None => {
                            let mut g = fb_task.lock().expect("fb lock");
                            g.connected = false;
                            g.closed = true;
                            break;
                        }
                        Some(Err(e)) => {
                            let mut g = fb_task.lock().expect("fb lock");
                            g.connected = false;
                            g.closed = true;
                            g.error = Some(e.to_string());
                            break;
                        }
                    }
                }
                cmd = cmd_rx.recv() => {
                    match cmd {
                        Some(Cmd::Close) | None => {
                            let _ = handle.command(Cmd::Close).await;
                            let mut g = fb_task.lock().expect("fb lock");
                            g.connected = false;
                            g.closed = true;
                            break;
                        }
                        Some(other) => {
                            if handle.command(other).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            }
        }
    });

    Ok(())
}

pub fn poll_state(ip: &str) -> VncStateDto {
    let fb = with_sessions(|map| map.get(ip).map(|e| e.fb.clone()));
    match fb {
        Some(f) => {
            let g = f.lock().expect("fb lock");
            VncStateDto {
                connected: g.connected,
                closed: g.closed,
                width: g.width,
                height: g.height,
                error: g.error.clone(),
            }
        }
        None => VncStateDto {
            connected: false,
            closed: true,
            width: 0,
            height: 0,
            error: None,
        },
    }
}

/// Бинарный кадр:
///   mode 0: [0][w u16][h u16][...rgba]  — полный кадр
///   mode 1: [1][w u16][h u16][count u16][ (x,y,w,h u16, rgba)* ] — патчи
/// Пустой Response (0 байт) — изменений нет.
pub fn poll_frame(ip: &str) -> Response {
    let fb = with_sessions(|map| map.get(ip).map(|e| e.fb.clone()));
    let Some(f) = fb else {
        return Response::new(Vec::new());
    };
    let mut g = f.lock().expect("fb lock");
    if !g.dirty || g.width == 0 || g.height == 0 || g.rgba.is_empty() {
        return Response::new(Vec::new());
    }
    g.dirty = false;

    let screen_area = g.width as usize * g.height as usize;
    let patches_area: usize = g
        .pending_patches
        .iter()
        .map(|p| p.width as usize * p.height as usize)
        .sum();

    if g.full_dirty || g.pending_patches.is_empty() || patches_area * 100 > screen_area * 55 {
        g.full_dirty = false;
        g.pending_patches.clear();
        let mut out = Vec::with_capacity(5 + g.rgba.len());
        out.push(0u8); // mode 0: полный кадр
        out.extend_from_slice(&g.width.to_le_bytes());
        out.extend_from_slice(&g.height.to_le_bytes());
        out.extend_from_slice(&g.rgba);
        return Response::new(out);
    }

    let patches = std::mem::take(&mut g.pending_patches);
    let total_bytes: usize = 7 + patches.iter().map(|p| 8 + p.rgba.len()).sum::<usize>();
    let mut out = Vec::with_capacity(total_bytes);
    out.push(1u8); // mode 1: патчи
    out.extend_from_slice(&g.width.to_le_bytes());
    out.extend_from_slice(&g.height.to_le_bytes());
    out.extend_from_slice(&(patches.len() as u16).to_le_bytes());
    for p in patches {
        out.extend_from_slice(&p.x.to_le_bytes());
        out.extend_from_slice(&p.y.to_le_bytes());
        out.extend_from_slice(&p.width.to_le_bytes());
        out.extend_from_slice(&p.height.to_le_bytes());
        out.extend_from_slice(&p.rgba);
    }
    Response::new(out)
}

pub async fn disconnect(ip: &str) {
    let entry = with_sessions(|map| map.remove(ip));
    if let Some(e) = entry {
        let _ = e.cmds.send(Cmd::Close).await;
    }
}

pub async fn send_pointer(ip: &str, x: u16, y: u16, mask: u8) {
    let sender = with_sessions(|map| map.get(ip).map(|e| e.cmds.clone()));
    if let Some(tx) = sender {
        let _ = tx.send(Cmd::Pointer { x, y, mask }).await;
    }
}

pub async fn send_key(ip: &str, keysym: u32, down: bool) {
    let sender = with_sessions(|map| map.get(ip).map(|e| e.cmds.clone()));
    if let Some(tx) = sender {
        let _ = tx.send(Cmd::Key { keysym, down }).await;
    }
}

pub async fn set_depth(ip: &str, depth_bits: u8) {
    let sender = with_sessions(|map| map.get(ip).map(|e| e.cmds.clone()));
    if let Some(tx) = sender {
        let _ = tx.send(Cmd::SetDepth(map_depth(depth_bits))).await;
    }
}

/// Пометить кадр как полностью устаревший: следующий poll_frame отдаст
/// mode 0 (полный кадр), патчи сбрасываются.
pub fn request_full_frame(ip: &str) {
    let fb = with_sessions(|map| map.get(ip).map(|e| e.fb.clone()));
    if let Some(f) = fb {
        let mut g = f.lock().expect("fb lock");
        if g.width > 0 && g.height > 0 && !g.rgba.is_empty() {
            g.pending_patches.clear();
            g.full_dirty = true;
            g.dirty = true;
        }
    }
}