use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use cc_ssh::{PtyEvent, PtySession, SshSession};
use serde::Serialize;

struct TermEntry {
    session: SshSession,
    pty: Arc<PtySession>,
}

static TERM_SESSIONS: Mutex<Option<HashMap<String, TermEntry>>> = Mutex::new(None);

fn with_terms<R>(f: impl FnOnce(&mut HashMap<String, TermEntry>) -> R) -> R {
    let mut guard = TERM_SESSIONS.lock().expect("term sessions mutex");
    let map = guard.get_or_insert_with(HashMap::new);
    f(map)
}

#[derive(Serialize)]
pub struct TermPollDto {
    pub chunks: Vec<String>,
    pub closed: bool,
    pub reason: Option<String>,
}

pub async fn open(ip: String, cols: u32, rows: u32, data_dir: &Path) -> Result<(), String> {
    close(&ip).await;
    let session = crate::cash_ops::connect_ssh(&ip, data_dir).await?;
    let pty = session
        .pty_open(cols.max(20), rows.max(5), "xterm-256color")
        .await
        .map_err(|e| format!("PTY: {e}"))?;
    with_terms(|map| {
        map.insert(ip, TermEntry { session, pty });
    });
    Ok(())
}

pub fn poll(ip: &str) -> TermPollDto {
    let pty = with_terms(|map| map.get(ip).map(|e| e.pty.clone()));
    let Some(pty) = pty else {
        return TermPollDto {
            chunks: Vec::new(),
            closed: true,
            reason: None,
        };
    };
    let mut chunks = Vec::new();
    let mut closed = false;
    let mut reason = None;
    while let Some(ev) = pty.poll() {
        match ev {
            PtyEvent::Data(s) => chunks.push(s),
            PtyEvent::Closed { reason: r, .. } => {
                closed = true;
                reason = r;
                break;
            }
        }
    }
    TermPollDto {
        chunks,
        closed,
        reason,
    }
}

pub fn write(ip: &str, data: &str) {
    let pty = with_terms(|map| map.get(ip).map(|e| e.pty.clone()));
    if let Some(p) = pty {
        p.write(data.as_bytes());
    }
}

pub fn resize(ip: &str, cols: u32, rows: u32) {
    let pty = with_terms(|map| map.get(ip).map(|e| e.pty.clone()));
    if let Some(p) = pty {
        p.resize(cols.max(20), rows.max(5));
    }
}

pub async fn close(ip: &str) {
    let entry = with_terms(|map| map.remove(ip));
    if let Some(e) = entry {
        e.pty.close();
        e.session.disconnect().await;
    }
}
