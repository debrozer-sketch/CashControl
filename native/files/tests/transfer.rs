//! Интеграционные тесты движка переносов: локальная ФС, демо, очередь.
use std::sync::{Arc, Mutex};

use ccfiles::demo::DemoFs;
use ccfiles::local::LocalFs;
use ccfiles::path;
use ccfiles::queue::*;
use ccfiles::transfer::*;
use ccfiles::vfs::*;

/// Источник с задержкой на чтение: делает отмену/паузу детерминированными.
struct SlowFs(LocalFs, u64);

struct Throttled {
    inner: Reader,
    delay_ms: u64,
    sleep: Option<std::pin::Pin<Box<tokio::time::Sleep>>>,
}

impl tokio::io::AsyncRead for Throttled {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if let Some(s) = self.sleep.as_mut() {
            if s.as_mut().poll(cx).is_pending() {
                return std::task::Poll::Pending;
            }
            self.sleep = None;
        }
        let r = self.inner.as_mut().poll_read(cx, buf);
        if let std::task::Poll::Ready(Ok(())) = &r {
            let d = self.delay_ms;
            self.sleep = Some(Box::pin(tokio::time::sleep(
                std::time::Duration::from_millis(d),
            )));
        }
        r
    }
}
use std::future::Future;

#[async_trait::async_trait]
impl FsSource for SlowFs {
    fn kind(&self) -> SourceKind {
        SourceKind::Local
    }
    fn id(&self) -> String {
        "local-slow".into()
    }
    fn label(&self) -> String {
        "slow".into()
    }
    async fn home(&self) -> FsResult<String> {
        self.0.home().await
    }
    async fn list(&self, p: &str) -> FsResult<Vec<Entry>> {
        self.0.list(p).await
    }
    async fn stat(&self, p: &str) -> FsResult<Entry> {
        self.0.stat(p).await
    }
    async fn mkdir(&self, p: &str) -> FsResult<()> {
        self.0.mkdir(p).await
    }
    async fn remove_file(&self, p: &str) -> FsResult<()> {
        self.0.remove_file(p).await
    }
    async fn remove_dir(&self, p: &str) -> FsResult<()> {
        self.0.remove_dir(p).await
    }
    async fn rename(&self, a: &str, b: &str) -> FsResult<()> {
        self.0.rename(a, b).await
    }
    async fn open_read(&self, p: &str, o: u64) -> FsResult<Reader> {
        let inner = self.0.open_read(p, o).await?;
        Ok(Box::pin(Throttled {
            inner,
            delay_ms: self.1,
            sleep: None,
        }))
    }
    async fn open_write(&self, p: &str, o: u64, t: bool) -> FsResult<Writer> {
        self.0.open_write(p, o, t).await
    }
}

fn sink() -> Arc<dyn Fn(Progress) + Send + Sync> {
    Arc::new(|_| {})
}

fn lp(p: &std::path::Path) -> String {
    path::normalize(&p.to_string_lossy())
}

async fn roots(fs: &dyn FsSource, base: &str, names: &[&str]) -> Vec<(String, Entry)> {
    let mut v = vec![];
    for n in names {
        let p = path::join(base, n);
        v.push((p.clone(), fs.stat(&p).await.unwrap()));
    }
    v
}

fn mk_tree(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("src/deep/er")).unwrap();
    std::fs::write(root.join("src/a.txt"), "alpha").unwrap();
    std::fs::write(root.join("src/deep/b.bin"), vec![7u8; 700_000]).unwrap();
    std::fs::write(root.join("src/deep/er/c.txt"), "gamma").unwrap();
    std::fs::create_dir_all(root.join("src/empty")).unwrap();
    std::fs::write(root.join("single.dat"), vec![1u8; 10]).unwrap();
}

fn count_parts(root: &std::path::Path) -> usize {
    fn walk(p: &std::path::Path, n: &mut usize) {
        for e in std::fs::read_dir(p).unwrap().flatten() {
            if e.file_name().to_string_lossy().ends_with(".ccpart") {
                *n += 1;
            }
            if e.path().is_dir() {
                walk(&e.path(), n);
            }
        }
    }
    let mut n = 0;
    walk(root, &mut n);
    n
}

#[tokio::test]
async fn copy_tree_local_preserves_content_and_time() {
    let d = tempfile::tempdir().unwrap();
    mk_tree(d.path());
    std::fs::create_dir(d.path().join("out")).unwrap();
    let fs: Source = Arc::new(LocalFs);
    let base = lp(d.path());
    let r = roots(fs.as_ref(), &base, &["src", "single.dat"]).await;
    let last = Arc::new(Mutex::new(Progress::default()));
    let l2 = last.clone();
    let out = run_copy(
        fs.clone(),
        r,
        fs.clone(),
        path::join(&base, "out"),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        Arc::new(move |p| *l2.lock().unwrap() = p),
    )
    .await;
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.files_done, 4);
    assert_eq!(
        std::fs::read(d.path().join("out/src/deep/b.bin"))
            .unwrap()
            .len(),
        700_000
    );
    assert_eq!(
        std::fs::read_to_string(d.path().join("out/src/deep/er/c.txt")).unwrap(),
        "gamma"
    );
    assert!(
        d.path().join("out/src/empty").is_dir(),
        "пустые папки копируются"
    );
    assert_eq!(count_parts(d.path()), 0, "временные .ccpart убраны");
    let m1 = std::fs::metadata(d.path().join("src/a.txt"))
        .unwrap()
        .modified()
        .unwrap();
    let m2 = std::fs::metadata(d.path().join("out/src/a.txt"))
        .unwrap()
        .modified()
        .unwrap();
    let diff = m1.duration_since(m2).unwrap_or_else(|e| e.duration());
    assert!(diff.as_secs() <= 1, "время изменения сохраняется");
    let p = last.lock().unwrap().clone();
    assert_eq!(p.bytes_total, 5 + 700_000 + 5 + 10);
    assert_eq!(p.bytes_done, p.bytes_total);
    assert_eq!(p.files_done, 4);
}

#[tokio::test]
async fn conflicts_all_policies() {
    let d = tempfile::tempdir().unwrap();
    let base = lp(d.path());
    std::fs::create_dir_all(d.path().join("a")).unwrap();
    std::fs::create_dir_all(d.path().join("b")).unwrap();
    std::fs::write(d.path().join("a/f.txt"), "NEW").unwrap();
    std::fs::write(d.path().join("b/f.txt"), "old").unwrap();
    let fs: Source = Arc::new(LocalFs);
    let run = |policy: ConflictPolicy, dec: Decision| {
        let fs = fs.clone();
        let base = base.clone();
        async move {
            let r = roots(fs.as_ref(), &path::join(&base, "a"), &["f.txt"]).await;
            run_copy(
                fs.clone(),
                r,
                fs.clone(),
                path::join(&base, "b"),
                CopyOptions {
                    policy,
                    ..Default::default()
                },
                Arc::new(FixedResolver(dec)),
                JobControl::new(),
                sink(),
            )
            .await
        }
    };
    let o = run(ConflictPolicy::Skip, Decision::Skip).await;
    assert_eq!((o.skipped, o.files_done), (1, 0));
    assert_eq!(
        std::fs::read_to_string(d.path().join("b/f.txt")).unwrap(),
        "old"
    );
    let o = run(ConflictPolicy::KeepBoth, Decision::Skip).await;
    assert_eq!(o.files_done, 1);
    assert_eq!(
        std::fs::read_to_string(d.path().join("b/f.txt")).unwrap(),
        "old"
    );
    assert_eq!(
        std::fs::read_to_string(d.path().join("b/f (1).txt")).unwrap(),
        "NEW"
    );
    let o = run(ConflictPolicy::Overwrite, Decision::Skip).await;
    assert_eq!(o.files_done, 1);
    assert_eq!(
        std::fs::read_to_string(d.path().join("b/f.txt")).unwrap(),
        "NEW"
    );
    // «только новее»: источник не новее — пропуск
    std::fs::write(d.path().join("b/f.txt"), "keep").unwrap();
    let o = run(ConflictPolicy::IfNewer, Decision::Skip).await;
    assert_eq!(o.skipped, 1);
    assert_eq!(
        std::fs::read_to_string(d.path().join("b/f.txt")).unwrap(),
        "keep"
    );
    // Ask -> решение резолвера, отмена прерывает всё
    let o = run(ConflictPolicy::Ask, Decision::Cancel).await;
    assert!(o.cancelled);
    assert_eq!(
        std::fs::read_to_string(d.path().join("b/f.txt")).unwrap(),
        "keep"
    );
    let o = run(ConflictPolicy::Ask, Decision::Overwrite).await;
    assert_eq!(o.files_done, 1);
    assert_eq!(
        std::fs::read_to_string(d.path().join("b/f.txt")).unwrap(),
        "NEW"
    );
    assert_eq!(count_parts(d.path()), 0);
}

#[tokio::test]
async fn copy_onto_itself_and_into_itself() {
    let d = tempfile::tempdir().unwrap();
    mk_tree(d.path());
    let fs: Source = Arc::new(LocalFs);
    let base = lp(d.path());
    // папку внутрь себя — запрещено, ничего не создаётся
    let r = roots(fs.as_ref(), &base, &["src"]).await;
    let o = run_copy(
        fs.clone(),
        r,
        fs.clone(),
        path::join(&base, "src/deep"),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        sink(),
    )
    .await;
    assert!(o.errors[0].contains("внутрь самой себя"), "{:?}", o.errors);
    assert!(!d.path().join("src/deep/src").exists());
    // файл сам на себя: не затирается нулями, создаётся копия
    let r = roots(fs.as_ref(), &base, &["single.dat"]).await;
    let o = run_copy(
        fs.clone(),
        r,
        fs.clone(),
        base.clone(),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        sink(),
    )
    .await;
    assert!(o.errors.is_empty(), "{:?}", o.errors);
    assert_eq!(
        std::fs::read(d.path().join("single.dat")).unwrap(),
        vec![1u8; 10]
    );
    assert_eq!(
        std::fs::read(d.path().join("single (1).dat")).unwrap(),
        vec![1u8; 10]
    );
}

#[tokio::test]
#[cfg(unix)]
async fn move_same_fs_is_rename_and_cross_fs_copies_then_deletes() {
    let d = tempfile::tempdir().unwrap();
    mk_tree(d.path());
    std::fs::create_dir(d.path().join("dest")).unwrap();
    let fs: Source = Arc::new(LocalFs);
    let base = lp(d.path());
    let ino = |p: &str| {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(p).unwrap().ino()
    };
    let before = ino(&d.path().join("src/deep/b.bin").to_string_lossy());
    let r = roots(fs.as_ref(), &base, &["src"]).await;
    let o = run_copy(
        fs.clone(),
        r,
        fs.clone(),
        path::join(&base, "dest"),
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
    assert!(!d.path().join("src").exists());
    assert_eq!(
        ino(&d.path().join("dest/src/deep/b.bin").to_string_lossy()),
        before,
        "тот же inode: данные не копировались"
    );
    // между разными источниками: копия + удаление источника, пустые папки убираются
    let demo = DemoFs::empty("x");
    demo.put("/in", true, 1, &[]);
    let dsrc: Source = demo.clone();
    let r = roots(fs.as_ref(), &base, &["dest"]).await;
    let o = run_copy(
        fs.clone(),
        r,
        dsrc.clone(),
        "/in".into(),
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
    assert!(
        !d.path().join("dest").exists(),
        "исходная папка убрана после переноса"
    );
    assert_eq!(
        demo.read_all("/in/dest/src/deep/b.bin").unwrap().len(),
        700_000
    );
    assert!(demo.exists("/in/dest/src/empty"));
}

#[tokio::test]
async fn move_keeps_source_when_part_failed() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("s")).unwrap();
    std::fs::write(d.path().join("s/ok.txt"), "1").unwrap();
    std::fs::write(d.path().join("s/skip.txt"), "2").unwrap();
    std::fs::create_dir_all(d.path().join("t/s")).unwrap();
    std::fs::write(d.path().join("t/s/skip.txt"), "existing").unwrap();
    let fs: Source = Arc::new(LocalFs);
    let base = lp(d.path());
    // разные «ФС» (id разный) принудим копированием через демо-обёртку: используем два LocalFs нельзя (id совпал),
    // поэтому проверяем сценарий на одной ФС: пропущенный файл остаётся в источнике, папка не удаляется
    let r = roots(fs.as_ref(), &base, &["s"]).await;
    let o = run_copy(
        fs.clone(),
        r,
        fs.clone(),
        path::join(&base, "t"),
        CopyOptions {
            move_mode: true,
            policy: ConflictPolicy::Skip,
            ..Default::default()
        },
        Arc::new(FixedResolver(Decision::Skip)),
        JobControl::new(),
        sink(),
    )
    .await;
    assert_eq!(o.skipped, 1);
    assert!(
        d.path().join("s/skip.txt").exists(),
        "пропущенный файл остался"
    );
    assert!(
        d.path().join("s").exists(),
        "папка с остатками не удаляется"
    );
    assert!(!d.path().join("s/ok.txt").exists());
    assert_eq!(
        std::fs::read_to_string(d.path().join("t/s/skip.txt")).unwrap(),
        "existing"
    );
    assert_eq!(
        std::fs::read_to_string(d.path().join("t/s/ok.txt")).unwrap(),
        "1"
    );
}

#[tokio::test]
async fn delete_tree_and_symlinks() {
    let d = tempfile::tempdir().unwrap();
    mk_tree(d.path());
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("precious.txt"), "keep me").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), d.path().join("src/link_to_dir")).unwrap();
        std::os::unix::fs::symlink(
            d.path().join("single.dat"),
            d.path().join("src/link_to_file"),
        )
        .unwrap();
        std::os::unix::fs::symlink("/definitely/not/here", d.path().join("src/broken")).unwrap();
    }
    let fs: Source = Arc::new(LocalFs);
    let base = lp(d.path());
    let r = roots(fs.as_ref(), &base, &["src"]).await;
    let o = run_delete(fs.clone(), r, JobControl::new(), sink()).await;
    assert!(o.errors.is_empty(), "{:?}", o.errors);
    assert!(!d.path().join("src").exists());
    assert!(
        outside.path().join("precious.txt").exists(),
        "ссылка на папку НЕ раскрывается при удалении"
    );
    assert!(
        d.path().join("single.dat").exists(),
        "цель ссылки на файл не тронута"
    );
    // удаление самой ссылки на папку
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), d.path().join("lnk")).unwrap();
        let r = roots(fs.as_ref(), &base, &["lnk"]).await;
        let o = run_delete(fs.clone(), r, JobControl::new(), sink()).await;
        assert!(o.errors.is_empty(), "{:?}", o.errors);
        assert!(!d.path().join("lnk").exists());
        assert!(outside.path().join("precious.txt").exists());
    }
}

#[tokio::test]
async fn copy_skips_symlinked_dirs_with_note() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("s")).unwrap();
    std::fs::write(d.path().join("s/f"), "x").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(d.path(), d.path().join("s/loop")).unwrap(); // цикл
        std::os::unix::fs::symlink(d.path().join("s/f"), d.path().join("s/flink")).unwrap();
    }
    std::fs::create_dir(d.path().join("t")).unwrap();
    let fs: Source = Arc::new(LocalFs);
    let base = lp(d.path());
    let r = roots(fs.as_ref(), &base, &["s"]).await;
    let o = run_copy(
        fs.clone(),
        r,
        fs.clone(),
        path::join(&base, "t"),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        sink(),
    )
    .await;
    assert!(o.errors.is_empty(), "{:?}", o.errors);
    #[cfg(unix)]
    {
        assert!(o
            .notes
            .iter()
            .any(|n| n.contains("ссылка на папку пропущена")));
        assert!(d.path().join("t/s/f").exists() && d.path().join("t/s/flink").exists());
        assert!(!d.path().join("t/s/loop").exists());
    }
}

#[tokio::test]
async fn cancel_mid_copy_leaves_no_partial_files() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("big.bin"), vec![3u8; 40 * 1024 * 1024]).unwrap();
    std::fs::create_dir(d.path().join("out")).unwrap();
    let fs: Source = Arc::new(SlowFs(LocalFs, 4));
    let dstfs: Source = Arc::new(LocalFs);
    let base = lp(d.path());
    let r = roots(fs.as_ref(), &base, &["big.bin"]).await;
    let ctrl = JobControl::new();
    let c2 = ctrl.clone();
    let seen = Arc::new(Mutex::new(false));
    let s2 = seen.clone();
    let o = run_copy(
        fs.clone(),
        r,
        dstfs,
        path::join(&base, "out"),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        ctrl,
        Arc::new(move |p: Progress| {
            if p.bytes_done > 2 * 1024 * 1024 {
                *s2.lock().unwrap() = true;
                c2.cancel();
            }
        }),
    )
    .await;
    assert!(*seen.lock().unwrap());
    assert!(o.cancelled);
    assert!(
        !d.path().join("out/big.bin").exists(),
        "недокопированный файл не остаётся под настоящим именем"
    );
    assert_eq!(count_parts(d.path()), 0, "и .ccpart подчищен");
}

#[tokio::test]
#[cfg(unix)]
async fn permission_error_is_reported_and_others_continue() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe_is_root() {
        return; // root читает всё — сценарий не воспроизвести
    }
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("s")).unwrap();
    std::fs::write(d.path().join("s/a.txt"), "a").unwrap();
    std::fs::write(d.path().join("s/secret.txt"), "s").unwrap();
    std::fs::set_permissions(
        d.path().join("s/secret.txt"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    std::fs::create_dir(d.path().join("t")).unwrap();
    let fs: Source = Arc::new(LocalFs);
    let base = lp(d.path());
    let r = roots(fs.as_ref(), &base, &["s"]).await;
    let o = run_copy(
        fs.clone(),
        r,
        fs.clone(),
        path::join(&base, "t"),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        sink(),
    )
    .await;
    assert_eq!(o.errors.len(), 1);
    assert!(o.errors[0].contains("secret.txt"));
    assert!(d.path().join("t/s/a.txt").exists());
}

#[cfg(unix)]
fn unsafe_is_root() -> bool {
    std::env::var("USER").map(|u| u == "root").unwrap_or(false)
        || std::fs::metadata("/proc/self")
            .map(|m| {
                use std::os::unix::fs::MetadataExt;
                m.uid() == 0
            })
            .unwrap_or(false)
}

#[tokio::test]
async fn demo_to_local_roundtrip_and_dir_size() {
    let demo = DemoFs::cash_server("K1", 1);
    let d = tempfile::tempdir().unwrap();
    let dfs: Source = demo.clone();
    let lfs: Source = Arc::new(LocalFs);
    let r = roots(
        dfs.as_ref(),
        "/home/tc/crystal-cash",
        &["logs", "README.txt"],
    )
    .await;
    let o = run_copy(
        dfs.clone(),
        r,
        lfs.clone(),
        lp(d.path()),
        CopyOptions::default(),
        Arc::new(FixedResolver(Decision::Overwrite)),
        JobControl::new(),
        sink(),
    )
    .await;
    assert!(o.errors.is_empty(), "{:?}", o.errors);
    assert_eq!(
        std::fs::read(d.path().join("logs/pos.log")).unwrap(),
        demo.read_all("/home/tc/crystal-cash/logs/pos.log").unwrap()
    );
    assert!(d.path().join("logs/archive/pos-2025-02-17.log.gz").exists());
    let (bytes, files, dirs) = dir_size(
        dfs.as_ref(),
        "/home/tc/crystal-cash/logs",
        &JobControl::new(),
    )
    .await
    .unwrap();
    assert_eq!((files, dirs), (5, 1));
    assert_eq!(bytes, 120_000 + 64_000 + 9_300 + 40_000 + 42_500);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_runs_jobs_asks_conflicts_pauses_and_cancels() {
    let d = tempfile::tempdir().unwrap();
    let base = lp(d.path());
    for n in ["a", "b", "c"] {
        std::fs::create_dir_all(d.path().join(n)).unwrap();
    }
    std::fs::write(d.path().join("a/same.txt"), "from-a").unwrap();
    std::fs::write(d.path().join("c/same.txt"), "in-c").unwrap();
    std::fs::write(d.path().join("a/big.bin"), vec![9u8; 30 * 1024 * 1024]).unwrap();
    let fs: Source = Arc::new(LocalFs);
    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
    let ev = events.clone();
    let finished = Arc::new(Mutex::new(Vec::<(JobId, JobState)>::new()));
    let fin = finished.clone();
    let (ctx, crx) = std::sync::mpsc::channel::<ConflictTicket>();
    let q = TransferQueue::new(tokio::runtime::Handle::current(), move |e| match e {
        QueueEvent::Conflict {
            ticket, conflict, ..
        } => {
            ev.lock()
                .unwrap()
                .push(format!("conflict:{}", conflict.name));
            ctx.send(ticket).unwrap();
        }
        QueueEvent::Finished(s, _) => fin.lock().unwrap().push((s.id, s.state)),
        QueueEvent::Changed(_) => {}
    });
    q.set_parallel(1);
    let r1 = roots(fs.as_ref(), &path::join(&base, "a"), &["same.txt"]).await;
    let j1 = q.enqueue(JobSpec {
        kind: JobKind::Copy,
        src: fs.clone(),
        dst: Some(fs.clone()),
        roots: r1,
        dst_dir: path::join(&base, "c"),
        policy: ConflictPolicy::Ask,
        title: "same".into(),
    });
    // вопрос о конфликте приходит событием; ответ «заменить»
    let ticket = tokio::task::spawn_blocking(move || {
        crx.recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    })
    .await
    .unwrap();
    ticket.answer(Decision::Overwrite, false);
    for _ in 0..100 {
        if finished.lock().unwrap().iter().any(|(id, _)| *id == j1) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(finished.lock().unwrap().contains(&(j1, JobState::Done)));
    assert_eq!(
        std::fs::read_to_string(d.path().join("c/same.txt")).unwrap(),
        "from-a"
    );
    // второй: большой файл, ставим на паузу и отменяем; третий в очереди отменяется без запуска
    let slow: Source = Arc::new(SlowFs(LocalFs, 3));
    let r2 = roots(fs.as_ref(), &path::join(&base, "a"), &["big.bin"]).await;
    let j2 = q.enqueue(JobSpec {
        kind: JobKind::Copy,
        src: slow.clone(),
        dst: Some(fs.clone()),
        roots: r2.clone(),
        dst_dir: path::join(&base, "b"),
        policy: ConflictPolicy::Overwrite,
        title: "big".into(),
    });
    let j3 = q.enqueue(JobSpec {
        kind: JobKind::Copy,
        src: slow.clone(),
        dst: Some(fs.clone()),
        roots: r2,
        dst_dir: path::join(&base, "c"),
        policy: ConflictPolicy::Overwrite,
        title: "big2".into(),
    });
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    q.pause(j2);
    assert_eq!(
        q.snapshots().iter().find(|s| s.id == j2).unwrap().state,
        JobState::Paused
    );
    q.cancel(j3);
    assert_eq!(
        q.snapshots().iter().find(|s| s.id == j3).unwrap().state,
        JobState::Cancelled
    );
    q.resume(j2);
    for _ in 0..200 {
        if q.active_count() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let st: Vec<_> = q.snapshots().iter().map(|s| (s.id, s.state)).collect();
    assert!(st.contains(&(j2, JobState::Done)), "{st:?}");
    assert!(st.contains(&(j3, JobState::Cancelled)));
    assert_eq!(
        std::fs::metadata(d.path().join("b/big.bin")).unwrap().len(),
        30 * 1024 * 1024
    );
    assert!(!d.path().join("c/big.bin").exists());
    q.clear_finished();
    assert!(q.snapshots().is_empty());
}
