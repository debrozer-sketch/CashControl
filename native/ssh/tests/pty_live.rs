
use cc_ssh::{AutoTrustGate, EventBus, HostKeyGate, SshConfig, SshSession};
use std::sync::Arc;
use std::time::Duration;

fn env_session() -> Option<SshSession> {
    let Ok(host) = std::env::var("CC4_SSH_HOST") else {
        eprintln!("пропущено: CC4_SSH_HOST не задан");
        return None;
    };
    let pass = std::env::var("CC4_SSH_PASS").unwrap_or_default();
    let passwords: Vec<String> = pass.lines().map(str::to_string).filter(|s| !s.is_empty()).collect();
    let (events, _rx) = EventBus::new(64);
    let gate: Arc<dyn HostKeyGate> = Arc::new(AutoTrustGate);
    let kh = std::env::temp_dir().join("cc4_pty_live_known_hosts");
    Some(SshSession::new(
        SshConfig::host(host)
            .port(22)
            .login("tc")
            .passwords(passwords.clone())
            .known_hosts(kh)
            .connect_timeout(Duration::from_secs(15))
            .exec_timeout(Duration::from_secs(30))
            .channel_limit(4)
            .keepalive(Some(Duration::from_secs(15)), 3)
            .auth_pause(Duration::from_millis(300)),
        gate,
        events,
    ))
}

fn collect_text(pty: &cc_ssh::PtySession, secs: u64) -> (String, Option<cc_ssh::PtyEvent>) {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    let mut text = String::new();
    loop {
        match pty.poll() {
            Some(cc_ssh::PtyEvent::Data(chunk)) => text.push_str(&chunk),
            Some(closed @ cc_ssh::PtyEvent::Closed { .. }) => return (text, Some(closed)),
            None => {
                if !pty.is_alive() || std::time::Instant::now() > deadline {
                    return (text, None);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[test]
fn pty_echo_utf8_resize_exit_code() {
    let Some(runtime_guard) = tokio_runtime() else {
        return;
    };
    let Some(session) = env_session() else { return };
    runtime_guard
        .block_on(async { session.connect().await })
        .expect("connect");

    let pty = runtime_guard
        .block_on(async { session.pty_open(80, 24, "xterm").await })
        .expect("pty open");
    assert!(pty.is_alive());

        let second = runtime_guard.block_on(async { session.pty_open(80, 24, "xterm").await });
    assert!(matches!(second, Err(cc_ssh::PtyError::AlreadyOpen)));

        let (banner, _) = collect_text(&pty, 10);
    assert!(!banner.is_empty(), "приглашение shell не получено");

        pty.write("echo сд-тест-123\n".as_bytes());
    let (text, closed) = collect_text(&pty, 10);
    assert!(closed.is_none(), "PTY закрылся сам: {closed:?}");
    assert!(text.contains("сд-тест-123"), "utf-8 потерян: {text:?}");

            pty.resize(120, 40);
    std::thread::sleep(Duration::from_millis(300));
    pty.write(b"stty size\n");
    let (text, _) = collect_text(&pty, 10);
    assert!(text.contains("40 120"), "resize не применился: {text:?}");

        pty.write(b"exit 7\n");
    let (_, event) = collect_text(&pty, 10);
    assert!(
        matches!(
            event,
            Some(cc_ssh::PtyEvent::Closed {
                exit_code: Some(7),
                ..
            })
        ),
        "код выхода 7 потерян: {event:?}"
    );
    assert!(!pty.is_alive());

        pty.write(b"nope\n");
    pty.resize(80, 24);
    assert!(pty.poll().is_none());

    runtime_guard.block_on(async { session.disconnect().await });
}

fn tokio_runtime() -> Option<tokio::runtime::Runtime> {
    Some(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime"),
    )
}
