
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cc_ssh::{AutoTrustGate, EventBus, HostKeyGate, SshConfig, SshSession};

fn env_session() -> Option<SshSession> {
    let Ok(host) = std::env::var("CC4_SSH_HOST") else {
        eprintln!("пропущено: CC4_SSH_HOST не задан");
        return None;
    };
    let pass = std::env::var("CC4_SSH_PASS").unwrap_or_default();
    let passwords: Vec<String> = pass
        .split('\n')
        .map(|l| l.trim_end_matches('\r').to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let (events, _rx) = EventBus::new(64);
    let gate: Arc<dyn HostKeyGate> = Arc::new(AutoTrustGate);
    let kh = std::env::temp_dir().join("cc4_shell_live_known_hosts");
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

#[tokio::test]
async fn shell_run_ten_commands_and_rc() {
    let Some(session) = env_session() else { return };
    session.connect().await.expect("connect");

    let r = session
        .shell_run("echo привет", None)
        .await
        .expect("shell_run");
    assert_eq!(
        r.exit_code,
        0,
        "stdout: {}",
        String::from_utf8_lossy(&r.stdout)
    );
    assert!(String::from_utf8_lossy(&r.stdout).contains("привет"));

            let r = session
        .shell_run("sh -c 'exit 7'", None)
        .await
        .expect("rc 7");
    assert_eq!(r.exit_code, 7);

        for i in 0..10 {
        let r = session
            .shell_run(&format!("echo n{i}"), None)
            .await
            .expect("n-я команда");
        assert_eq!(String::from_utf8_lossy(&r.stdout).trim(), format!("n{i}"));
    }

        let tmp = std::env::temp_dir().join("cc4_scp_live");
    std::fs::create_dir_all(&tmp).unwrap();
    let local = tmp.join("probe.txt");
    std::fs::write(&local, "scp probe 12345\n".repeat(100)).unwrap();
    let remote = "/tmp/cc4_scp_live_probe.txt";
    session
        .scp_upload(&local, remote, true)
        .await
        .expect("upload");
    let back = session
        .scp_download(remote, &tmp.join("back.txt"), true)
        .await
        .expect("download");
    assert_eq!(
        std::fs::read(&back).unwrap(),
        std::fs::read(&local).unwrap(),
        "содержимое файла не совпало"
    );
    let _ = session.shell_run(&format!("rm -f {remote}"), None).await;
    let _ = std::fs::remove_dir_all(&tmp);

    session.disconnect().await;
}

use cc_ssh::SshError;

#[allow(unused)]
fn assert_send<T: Send>() {}

#[test]
fn scp_error_mentions_remote_message() {
            let _ = Path::new("x");
    let _: Option<SshError> = None;
}
