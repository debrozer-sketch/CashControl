//! Живая приёмка SFTP ядра (срез 3в): CC4_SSH_HOST, CC4_SSH_PASS.
//! Только /tmp и малые файлы; удаление за собой. Без env — пропуск.

use cc_ssh::{AutoTrustGate, EventBus, HostKeyGate, SshSession};
use std::sync::Arc;
use std::time::Duration;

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
    let kh = std::env::temp_dir().join("cc4_sftp_live_known_hosts");
    Some(SshSession::new(
        host,
        22,
        "tc",
        passwords,
        kh,
        gate,
        events,
        Duration::from_secs(15),
        Duration::from_secs(30),
        4,
        Some(Duration::from_secs(15)),
        3,
        Duration::from_millis(300),
    ))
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

#[test]
fn sftp_list_stat_upload_download_atomic() {
    let Some(runtime_guard) = tokio_runtime() else {
        return;
    };
    let Some(session) = env_session() else { return };

    runtime_guard
        .block_on(async { session.connect().await })
        .expect("connect");

    let sftp = runtime_guard
        .block_on(async { session.sftp_open().await })
        .expect("sftp open");

    // повторный open — AlreadyOpen (лимит 1 sftp на сессию)
    let second = runtime_guard.block_on(async { session.sftp_open().await });
    assert!(matches!(second, Err(cc_ssh::sftp::SftpError::AlreadyOpen)));

    // list_dir + stat (чтение)
    let entries = runtime_guard
        .block_on(async { sftp.list_dir("/tmp").await })
        .expect("list_dir /tmp");
    assert!(!entries.is_empty(), "в /tmp пусто — неожиданно");

    let dir_meta = runtime_guard
        .block_on(async { sftp.stat("/tmp").await })
        .expect("stat /tmp");
    assert!(dir_meta.is_dir());

    // mkdir/rmdir в /tmp
    runtime_guard
        .block_on(async { sftp.mkdir("/tmp/cc4_sftp_live", Some(0o755)).await })
        .expect("mkdir");
    let listed = runtime_guard
        .block_on(async { sftp.list_dir("/tmp").await })
        .expect("re-list");
    assert!(listed.iter().any(|e| e.name == "cc4_sftp_live" && e.is_dir));
    runtime_guard
        .block_on(async { sftp.rmdir("/tmp/cc4_sftp_live").await })
        .expect("rmdir");

    // upload с прогрессом (малый файл, atomic)
    let local = std::env::temp_dir().join("cc4_sftp_live_up.bin");
    std::fs::write(&local, vec![0x5Au8; 70_000]).unwrap();
    runtime_guard
        .block_on(async {
            sftp.upload(
                &local,
                "/tmp/cc4_sftp_live.bin",
                Default::default(),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
        })
        .expect("upload");
    let progress = sftp.drain_progress();
    let last = progress.last().expect("прогресс загрузки");
    assert_eq!(last.transferred, 70_000);
    assert!(last.done);

    // atomic-запись поверх (posix-rename)
    runtime_guard
        .block_on(async {
            sftp.write_file_atomic("/tmp/cc4_sftp_live.bin", b"atomic".to_vec(), Some(0o600))
                .await
        })
        .expect("write_file_atomic");

    // download обратно
    let down = std::env::temp_dir().join("cc4_sftp_live_down.bin");
    runtime_guard
        .block_on(async {
            sftp.download(
                "/tmp/cc4_sftp_live.bin",
                &down,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
        })
        .expect("download");
    assert_eq!(std::fs::read(&down).unwrap(), b"atomic");

    // read_file с лимитом
    let data = runtime_guard
        .block_on(async { sftp.read_file("/tmp/cc4_sftp_live.bin", 1024).await })
        .expect("read_file");
    assert_eq!(data, b"atomic");

    // зачистка
    runtime_guard
        .block_on(async { sftp.remove("/tmp/cc4_sftp_live.bin").await })
        .expect("remove");
    let _ = std::fs::remove_file(&local);
    let _ = std::fs::remove_file(&down);

    // rename после пересоздания
    runtime_guard
        .block_on(async {
            sftp.write_file_atomic("/tmp/cc4_sftp_live_a", b"r".to_vec(), None)
                .await
        })
        .expect("write a");
    runtime_guard
        .block_on(async {
            sftp.rename("/tmp/cc4_sftp_live_a", "/tmp/cc4_sftp_live_b")
                .await
        })
        .expect("rename");
    runtime_guard
        .block_on(async { sftp.remove("/tmp/cc4_sftp_live_b").await })
        .expect("remove b");

    runtime_guard.block_on(async { sftp.close() });
    runtime_guard.block_on(async { session.disconnect().await });
}
