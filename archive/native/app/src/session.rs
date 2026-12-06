
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use cc_ssh::{GateVerdict, HostKeyDecision, HostKeyGate, SshSession};

use crate::collect::{self, SessionInfo};

#[derive(Debug)]
pub enum TabEvent {
        Status(&'static str),
    Info(SessionInfo),
    HostKey {
        decision: HostKeyDecision,
        fingerprint: String,
        reply: mpsc::Sender<bool>,
    },
        Authed(String),
}

pub(crate) fn needs_hostkey_prompt(decision: HostKeyDecision, confirm_first_key: bool) -> bool {
    match decision {
        HostKeyDecision::Trusted => false,
        HostKeyDecision::FirstUse => confirm_first_key,
        HostKeyDecision::Mismatch => true,
    }
}

struct UiGate {
    tx: mpsc::Sender<TabEvent>,
    confirm_first_key: bool,
}

#[async_trait::async_trait]
impl HostKeyGate for UiGate {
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
        let tx = self.tx.clone();
        let (rtx, rrx) = mpsc::channel::<bool>();
        let _ = tx.send(TabEvent::HostKey {
            decision,
            fingerprint,
            reply: rtx,
        });
                        let verdict = tokio::task::spawn_blocking(move || {
            rrx.recv_timeout(std::time::Duration::from_secs(180)).ok()
        })
        .await;
        match verdict {
            Ok(Some(true)) => GateVerdict::Accept,
            _ => GateVerdict::Reject,
        }
    }
}

pub fn status_after_ping(current: &str, alive: bool) -> &'static str {
    match (current, alive) {
        ("connecting", true) => "online",
        (_, false) => "offline",
        (_, true) => "online",
    }
}

pub struct TabSession {
    pub stop: mpsc::Sender<()>,
}

pub fn spawn_tab(
    host: String,
    cfg: crate::config::ConnectionSettings,
    passwords: Vec<String>,
    key: Option<String>,
    known_hosts: std::path::PathBuf,
) -> (TabSession, mpsc::Receiver<TabEvent>) {
    let (tx, rx) = mpsc::channel::<TabEvent>();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();

    let confirm = cfg.ssh_confirm_first_key;
    std::thread::Builder::new()
        .name(format!("cc-app:{host}"))
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(session_loop(SessionLoopArgs {
                host,
                cfg,
                passwords,
                key,
                known_hosts,
                confirm_first_key: confirm,
                tx,
                stop: stop_rx,
            }));
        })
        .expect("spawn tab thread");

    (TabSession { stop: stop_tx }, rx)
}

struct SessionLoopArgs {
    host: String,
    cfg: crate::config::ConnectionSettings,
    passwords: Vec<String>,
    key: Option<String>,
    known_hosts: std::path::PathBuf,
    confirm_first_key: bool,
    tx: mpsc::Sender<TabEvent>,
    stop: mpsc::Receiver<()>,
}

async fn session_loop(args: SessionLoopArgs) {
    let SessionLoopArgs {
        host,
        cfg,
        mut passwords,
        key,
        known_hosts,
        confirm_first_key,
        tx,
        stop,
    } = args;
    let _ = tx.send(TabEvent::Status("connecting"));
    if let Some(k) = key {
                        passwords.retain(|p| *p != k);
        passwords.insert(0, k);
    }

    let (events, mut event_rx) = cc_ssh::EventBus::new(16);
    let gate: Arc<dyn HostKeyGate> = Arc::new(UiGate {
        tx: tx.clone(),
        confirm_first_key,
    });
    let session = Arc::new(SshSession::new(
        host.clone(),
        cfg.ssh_port,
        cfg.ssh_login.clone(),
        passwords.clone(),
        known_hosts,
        gate,
        events,
        Duration::from_secs_f64(cfg.connect_timeout.max(1.0)),
        Duration::from_secs_f64(cfg.timeout.max(1.0)),
        4,
        Some(Duration::from_secs(15)),
        3,
        Duration::from_secs(1),
    ));

    let connect_result = session.connect().await;
    let mut alive = connect_result.is_ok();
    let mut _successful: Option<String> = None;
    if let Ok(fp) = &connect_result {
        _successful = Some(fp.clone());
    }
    if let Err(e) = &connect_result {
                eprintln!("connect {host}: {e}");
        let _ = tx.send(TabEvent::Status("error"));
        drain_events(&mut event_rx, &tx);
        return;
    }
            if let Ok(Some(pw)) = tokio::task::spawn_blocking({
        let s = session.clone();
        move || s.successful_password()
    })
    .await
    {
        let _ = tx.send(TabEvent::Authed(pw));
    }

        let usb = collect::load_usb_map();
    let info = collect::collect_all(&session, &usb).await;
    let _ = tx.send(TabEvent::Info(info));
    let _ = tx.send(TabEvent::Status("online"));

        let mut ticker = tokio::time::interval(Duration::from_secs_f64(cfg.ping_interval.max(1.0)));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await;
    loop {
        if stop.try_recv().is_ok() {
            break;
        }
        tokio::select! {
            _ = ticker.tick() => {
                let ok = session
                    .exec("true", Some(Duration::from_secs(5)))
                    .await
                    .map(|r| r.exit_code == 0)
                    .unwrap_or(false);
                let new_alive = ok;
                if new_alive != alive {
                    alive = new_alive;
                    let _ = tx.send(TabEvent::Status(status_after_ping("online", alive)));
                    if !alive {
                        break;
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(200)) => {
                continue;
            }
        }
        drain_events(&mut event_rx, &tx);
    }
}

fn drain_events(
    rx: &mut tokio::sync::mpsc::Receiver<cc_ssh::SshEvent>,
    tx: &mpsc::Sender<TabEvent>,
) {
    while let Ok(ev) = rx.try_recv() {
        if let cc_ssh::SshEvent::HostKey {
            decision,
            expected_fingerprint: _,
            algorithm,
            bits,
            actual_fingerprint,
        } = ev
        {
                                    let _ = (decision, algorithm, bits, actual_fingerprint, tx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_transitions() {
        assert_eq!(status_after_ping("connecting", true), "online");
        assert_eq!(status_after_ping("online", true), "online");
        assert_eq!(status_after_ping("online", false), "offline");
        assert_eq!(status_after_ping("offline", true), "online");
    }

    #[test]
    fn hostkey_prompt_matrix() {
        assert!(!needs_hostkey_prompt(HostKeyDecision::Trusted, true));
        assert!(needs_hostkey_prompt(HostKeyDecision::FirstUse, true));
        assert!(!needs_hostkey_prompt(HostKeyDecision::FirstUse, false));
        assert!(needs_hostkey_prompt(HostKeyDecision::Mismatch, false));
    }
}
