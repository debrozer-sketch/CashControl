//! Интеграционные тесты против реального sshd (SFTP_TEST_PORT, по умолчанию 2222).
//! Пользователь sftpuser / пароль secret123. Unix-only: sshd, pkill, symlink.
#![cfg(unix)]
use std::sync::{Arc, Mutex};

use ccfiles::demo::DemoFs;
use ccfiles::local::LocalFs;
use ccfiles::path;
use ccfiles::sftp::*;
use ccfiles::transfer::*;
use ccfiles::vfs::*;

fn port() -> u16 {
    std::env::var("SFTP_TEST_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(2222)
}

fn reachable() -> bool {
    let ok = std::net::TcpStream::connect_timeout(
        &format!("127.0.0.1:{}", port()).parse().unwrap(),
        std::time::Duration::from_millis(500),
    )
    .is_ok();
    if !ok && std::env::var("REQUIRE_SFTP").is_ok() {
        panic!(
            "sshd недоступен на порту {}, а REQUIRE_SFTP задан — тест нельзя пропускать",
            port()
        );
    }
    ok
}

fn kh_path() -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("cc-files-test-kh-{}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn prompt(answer: PromptAnswer) -> PromptFn {
    Arc::new(move |_| answer)
}

fn pw(user: &str, p: &str) -> Arc<SftpFs> {
    let fs = SftpFs::new(
        SftpConfig::new("127.0.0.1", port(), user),
        kh_path(),
        prompt(PromptAnswer::Trust),
    );
    // connect блокирующе: tokio::test не всегда удобен для хелпера.
    tokio::runtime::Handle::current().block_on(fs.connect(p));
    fs
}

fn sink() -> Arc<dyn Fn(Progress) + Send + Sync> {
    Arc::new(|_| {})
}

fn rnd(n: usize) -> Vec<u8> {
    let mut x: u64 = 0x9E3779B97F4A7C15;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

async fn base(fs: &SftpFs, name: &str) -> String {
    let home = fs.home().await.unwrap();
    let b = path::join(&home, &format!("{name}_{}", std::process::id()));
    let _ = fs.mkdir(&b).await;
    b
}

async fn cleanup(fs: Arc<SftpFs>, b: &str) {
    let e = fs.stat(b).await.unwrap();
    let fsd: Source = fs;
    let _ = run_delete(fsd, vec![(b.to_string(), e)], JobControl::new(), sink()).await;
}

#[tokio::test]
async fn auth_password_and_failures() {
    if !reachable() {
        eprintln!("sshd недоступен — пропуск");
        return;
    }
    let fs = pw("sftpuser", "secret123");
    assert_eq!(fs.home().await.unwrap(), "/home/sftpuser");
    assert!(fs.is_alive());
    fs.close().await;
    assert!(!fs.is_alive());
    // неверный пароль — понятная ошибка, не паника
    let bad = SftpFs::new(
        SftpConfig::new("127.0.0.1", port(), "sftpuser"),
        kh_path(),
        prompt(PromptAnswer::Trust),
    );
    let e = bad.connect("wrong").await.unwrap_err();
    assert_eq!(e.kind, ErrKind::Permission);
    assert!(e.msg.contains("отклонил вход"), "{}", e.msg);
    // недоступный порт
    let down = SftpFs::new(
        SftpConfig::new("127.0.0.1", 1, "u"),
        kh_path(),
        prompt(PromptAnswer::Trust),
    );
    let e = down.connect("x").await.unwrap_err();
    assert_eq!(e.kind, ErrKind::Disconnected);
    assert!(
        e.msg.starts_with("Нет соединения с 127.0.0.1:1"),
        "{}",
        e.msg
    );
}

#[tokio::test]
async fn host_key_prompt_is_consulted_and_can_reject() {
    if !reachable() {
        return;
    }
    // Замыкание со счётчиком вызовов.
    let seen = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    let reject: PromptFn = Arc::new(move |q: HostKeyQuestion| {
        s2.lock().unwrap().push((
            format!("{}:{}", q.host, q.port),
            format!("{} {}", q.algorithm, q.fingerprint),
        ));
        PromptAnswer::Reject
    });
    let fs = SftpFs::new(
        SftpConfig::new("127.0.0.1", port(), "sftpuser"),
        kh_path(),
        reject,
    );
    let e = fs.connect("secret123").await.unwrap_err();
    assert!(e.msg.contains("отклонён пользователем"), "{}", e.msg);
    let s = seen.lock().unwrap().clone();
    assert_eq!(s.len(), 1);
    assert!(s[0].1.contains("SHA256:"), "{:?}", s);
    let ok = SftpFs::new(
        SftpConfig::new("127.0.0.1", port(), "sftpuser"),
        kh_path(),
        prompt(PromptAnswer::Trust),
    );
    ok.connect("secret123").await.unwrap();
}

#[tokio::test]
async fn fs_operations_and_error_mapping() {
    if !reachable() {
        return;
    }
    let fs = pw("sftpuser", "secret123");
    let b = base(&fs, "ops").await;
    // mkdir / дубликат
    let d = path::join(&b, "dir");
    fs.mkdir(&d).await.unwrap();
    let e = fs.mkdir(&d).await.unwrap_err();
    assert!(matches!(e.kind, ErrKind::Exists | ErrKind::Other), "{e:?}");
    // запись/чтение, докачка с offset
    let f = path::join(&d, "data.bin");
    let data = rnd(3_000_000);
    {
        use tokio::io::AsyncWriteExt;
        let mut w = fs.open_write(&f, 0, true).await.unwrap();
        w.write_all(&data).await.unwrap();
        w.shutdown().await.unwrap();
    }
    let st = fs.stat(&f).await.unwrap();
    assert_eq!(st.size, 3_000_000);
    assert_eq!(st.kind, EntryKind::File);
    {
        use tokio::io::AsyncReadExt;
        let mut r = fs.open_read(&f, 2_999_990).await.unwrap();
        let mut tail = vec![];
        r.read_to_end(&mut tail).await.unwrap();
        assert_eq!(tail, &data[2_999_990..]);
    }
    // time + chmod
    fs.set_mtime(&f, 1_700_000_000).await.unwrap();
    assert_eq!(fs.stat(&f).await.unwrap().modified, 1_700_000_000);
    fs.chmod(&f, 0o640).await.unwrap();
    assert_eq!(fs.stat(&f).await.unwrap().mode, Some(0o640));
    // rename
    let g = path::join(&d, "renamed.bin");
    fs.rename(&f, &g).await.unwrap();
    assert!(fs.stat(&f).await.is_err());
    // листинг без . и ..
    let l = fs.list(&d).await.unwrap();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].name, "renamed.bin");
    // ошибки
    assert_eq!(
        fs.stat(&path::join(&d, "nope")).await.unwrap_err().kind,
        ErrKind::NotFound
    );
    assert_eq!(
        fs.list(&path::join(&b, "nope")).await.unwrap_err().kind,
        ErrKind::NotFound
    );
    assert_eq!(
        fs.list("/root").await.unwrap_err().kind,
        ErrKind::Permission
    );
    let ne = fs.remove_dir(&d).await.unwrap_err();
    assert!(
        matches!(ne.kind, ErrKind::NotEmpty | ErrKind::Other),
        "{ne:?}"
    );
    // ссылки: на папку ведут себя как папка
    std::os::unix::fs::symlink(&d, format!("{b}/lnk")).unwrap();
    let ls = fs.list(&b).await.unwrap();
    let lnk = ls.iter().find(|e| e.name == "lnk").unwrap();
    assert_eq!(lnk.kind, EntryKind::Symlink);
    assert!(lnk.link_to_dir && lnk.is_dir());
    cleanup(fs, &b).await;
}

#[tokio::test]
async fn cross_copy_local_sftp_demo_and_move_rename() {
    if !reachable() {
        return;
    }
    let sftp = pw("sftpuser", "secret123");
    let b = base(&sftp, "xcopy").await;
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("tree/sub")).unwrap();
    let big = rnd(5_000_000);
    std::fs::write(d.path().join("tree/big.bin"), &big).unwrap();
    std::fs::write(d.path().join("tree/sub/small.txt"), "привет, мир").unwrap();
    std::fs::write(d.path().join("tree/zero"), "").unwrap();
    let t0 = 1_650_000_000;
    {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(d.path().join("tree/big.bin"))
            .unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(t0))
            .unwrap();
    }
    let local: Source = Arc::new(LocalFs);
    let remote: Source = sftp.clone();
    let lroot = path::normalize(&d.path().to_string_lossy());
    let ent = local.stat(&path::join(&lroot, "tree")).await.unwrap();
    let last = Arc::new(Mutex::new(Progress::default()));
    let l2 = last.clone();
    // локальный -> SFTP
    let o = run_copy(
        local.clone(),
        vec![(path::join(&lroot, "tree"), ent)],
        remote.clone(),
        b.clone(),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        Arc::new(move |p| *l2.lock().unwrap() = p),
    )
    .await;
    assert!(o.errors.is_empty(), "{:?}", o.errors);
    assert_eq!(
        std::fs::read(format!("{b}/tree/big.bin")).unwrap(),
        big,
        "байт в байт"
    );
    assert_eq!(
        std::fs::read(format!("{b}/tree/zero")).unwrap().len(),
        0,
        "пустые файлы"
    );
    assert_eq!(
        remote
            .stat(&format!("{b}/tree/big.bin"))
            .await
            .unwrap()
            .modified,
        t0 as i64,
        "время сохранено"
    );
    let fin = last.lock().unwrap().clone();
    assert_eq!(fin.bytes_done, fin.bytes_total);
    assert!(std::fs::read_dir(format!("{b}/tree")).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".ccpart")));
    // повторное копирование с перезаписью поверх существующих (SFTP rename не затирает)
    let ent = local.stat(&path::join(&lroot, "tree")).await.unwrap();
    std::fs::write(d.path().join("tree/sub/small.txt"), "новая версия").unwrap();
    let o = run_copy(
        local.clone(),
        vec![(path::join(&lroot, "tree"), ent)],
        remote.clone(),
        b.clone(),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        sink(),
    )
    .await;
    assert!(o.errors.is_empty(), "{:?}", o.errors);
    assert_eq!(
        std::fs::read_to_string(format!("{b}/tree/sub/small.txt")).unwrap(),
        "новая версия"
    );
    // SFTP -> демо-сервер (два разных удалённых источника через ПК-память)
    let demo = DemoFs::empty("K2");
    demo.put("/in", true, 1, &[]);
    let dsrc: Source = demo.clone();
    let ent = remote.stat(&format!("{b}/tree")).await.unwrap();
    let o = run_copy(
        remote.clone(),
        vec![(format!("{b}/tree"), ent)],
        dsrc,
        "/in".into(),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        sink(),
    )
    .await;
    assert!(o.errors.is_empty(), "{:?}", o.errors);
    assert_eq!(demo.read_all("/in/tree/big.bin").unwrap(), big);
    // перенос внутри SFTP — rename, без копирования данных
    remote.mkdir(&format!("{b}/moved")).await.unwrap();
    let ent = remote.stat(&format!("{b}/tree")).await.unwrap();
    let ino = |p: &str| {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(p).unwrap().ino()
    };
    let before = ino(&format!("{b}/tree/big.bin"));
    let o = run_copy(
        remote.clone(),
        vec![(format!("{b}/tree"), ent)],
        remote.clone(),
        format!("{b}/moved"),
        CopyOptions {
            move_mode: true,
            ..Default::default()
        },
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        sink(),
    )
    .await;
    assert!(o.errors.is_empty(), "{:?}", o.errors);
    assert!(!std::path::Path::new(&format!("{b}/tree")).exists());
    assert_eq!(ino(&format!("{b}/moved/tree/big.bin")), before);
    // SFTP -> локальный
    let out = tempfile::tempdir().unwrap();
    let ent = remote.stat(&format!("{b}/moved/tree")).await.unwrap();
    let o = run_copy(
        remote.clone(),
        vec![(format!("{b}/moved/tree"), ent)],
        local.clone(),
        path::normalize(&out.path().to_string_lossy()),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        sink(),
    )
    .await;
    assert!(o.errors.is_empty(), "{:?}", o.errors);
    assert_eq!(std::fs::read(out.path().join("tree/big.bin")).unwrap(), big);
    cleanup(sftp, &b).await;
}

#[tokio::test]
async fn reconnects_after_server_drops_session() {
    if !reachable() {
        return;
    }
    let fs = pw("sftpuser", "secret123");
    assert!(fs.list("/home/sftpuser").await.is_ok());
    // сервер рвёт все сессии пользователя
    for _ in 0..3 {
        let _ = std::process::Command::new("pkill")
            .args(["-u", "sftpuser", "-f", "sshd"])
            .status();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    // следующая операция сама переподключается
    let mut ok = false;
    for _ in 0..5 {
        if fs.list("/home/sftpuser").await.is_ok() {
            ok = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
    assert!(ok, "после обрыва соединение не восстановилось");
}
