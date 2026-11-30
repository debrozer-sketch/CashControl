//! Движок переносов: потоковое копирование/перенос/удаление деревьев между
//! любыми двумя `FsSource` с прогрессом, скоростью, паузой, отменой и
//! разрешением конфликтов имён. Запись идёт во временный `.ccpart` с
//! переименованием по завершении, размер проверяется.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::path;
use crate::vfs::*;

pub const CHUNK: usize = 256 * 1024;
pub const PART_SUFFIX: &str = ".ccpart";

// ---------- управление заданием ----------

#[derive(Clone, Default)]
pub struct JobControl {
    cancelled: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
}

impl JobControl {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }
    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
    /// Точка кооперативной отмены/паузы между чанками.
    pub async fn checkpoint(&self) -> FsResult<()> {
        loop {
            if self.is_cancelled() {
                return Err(FsError::cancelled());
            }
            if !self.is_paused() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
    }
}

// ---------- прогресс ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: usize,
    pub files_total: usize,
    pub current: String,
    pub speed: f64,
    pub eta: Option<u64>,
}

impl Progress {
    pub fn percent(&self) -> i32 {
        if self.bytes_total == 0 {
            return if self.files_total > 0 && self.files_done >= self.files_total {
                100
            } else {
                0
            };
        }
        (((self.bytes_done.min(self.bytes_total)) as f64 / self.bytes_total as f64) * 100.0).round()
            as i32
    }
}

type Sink = Arc<dyn Fn(Progress) + Send + Sync>;

pub struct Tracker {
    p: Progress,
    sink: Sink,
    start: Instant,
    sample_t: Instant,
    sample_b: u64,
    last_emit: Instant,
    ema: f64,
}

impl Tracker {
    pub fn new(sink: Sink, bytes_total: u64, files_total: usize) -> Self {
        let now = Instant::now();
        Tracker {
            p: Progress {
                bytes_total,
                files_total,
                ..Default::default()
            },
            sink,
            start: now,
            sample_t: now,
            sample_b: 0,
            last_emit: now - Duration::from_secs(1),
            ema: 0.0,
        }
    }
    pub fn start_file(&mut self, name: &str) {
        self.p.current = name.to_string();
        self.emit(true);
    }
    pub fn add_bytes(&mut self, n: u64) {
        self.p.bytes_done += n;
        self.emit(false);
    }
    /// Откат прогресса файла (ошибка/пропуск), чтобы итог не врал.
    pub fn sub_bytes(&mut self, n: u64) {
        self.p.bytes_done = self.p.bytes_done.saturating_sub(n);
    }
    pub fn file_done(&mut self) {
        self.p.files_done += 1;
        self.emit(true);
    }
    pub fn snapshot(&self) -> Progress {
        self.p.clone()
    }
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
    fn emit(&mut self, force: bool) {
        let now = Instant::now();
        let dt = now.duration_since(self.sample_t).as_secs_f64();
        if dt >= 0.25 {
            let inst = (self.p.bytes_done.saturating_sub(self.sample_b)) as f64 / dt;
            self.ema = if self.ema == 0.0 {
                inst
            } else {
                0.7 * self.ema + 0.3 * inst
            };
            self.sample_t = now;
            self.sample_b = self.p.bytes_done;
        }
        if force || now.duration_since(self.last_emit) >= Duration::from_millis(100) {
            self.last_emit = now;
            self.p.speed = self.ema;
            let left = self.p.bytes_total.saturating_sub(self.p.bytes_done);
            self.p.eta = if self.ema > 1.0 && left > 0 {
                Some((left as f64 / self.ema).ceil() as u64)
            } else {
                None
            };
            (self.sink)(self.p.clone());
        }
    }
}

// ---------- конфликты ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictPolicy {
    Ask,
    Overwrite,
    Skip,
    IfNewer,
    KeepBoth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Overwrite,
    Skip,
    KeepBoth,
    Cancel,
}

#[derive(Clone, Debug)]
pub struct Conflict {
    pub path: String,
    pub name: String,
    pub src: Entry,
    pub dst: Entry,
}

#[async_trait::async_trait]
pub trait Resolver: Send + Sync {
    /// Вернуть решение и признак «применять ко всем следующим».
    async fn resolve(&self, c: Conflict) -> (Decision, bool);
}

/// Резолвер без вопросов (для тестов и фоновых политик).
pub struct FixedResolver(pub Decision);
#[async_trait::async_trait]
impl Resolver for FixedResolver {
    async fn resolve(&self, _: Conflict) -> (Decision, bool) {
        (self.0, false)
    }
}

// ---------- план ----------

#[derive(Clone, Debug)]
pub struct Unit {
    /// путь относительно целевой папки: `top/sub/file`
    pub rel: String,
    pub src: String,
    pub entry: Entry,
}

#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub units: Vec<Unit>,
    pub bytes: u64,
    pub files: usize,
    pub notes: Vec<String>,
}

/// `for_delete`: ссылки на папки попадают в план как листья (удаляется сама ссылка,
/// цель не раскрывается); при копировании такие ссылки пропускаются.
pub async fn scan(
    src: &dyn FsSource,
    roots: &[(String, Entry)],
    ctrl: &JobControl,
) -> FsResult<Scan> {
    scan_mode(src, roots, ctrl, false).await
}

pub async fn scan_mode(
    src: &dyn FsSource,
    roots: &[(String, Entry)],
    ctrl: &JobControl,
    for_delete: bool,
) -> FsResult<Scan> {
    let mut out = Scan::default();
    for (p, e) in roots {
        scan_one(src, p, &e.name, e, ctrl, &mut out, 0, for_delete).await?;
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn scan_one<'a>(
    src: &'a dyn FsSource,
    p: &'a str,
    rel: &'a str,
    e: &'a Entry,
    ctrl: &'a JobControl,
    out: &'a mut Scan,
    depth: usize,
    for_delete: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = FsResult<()>> + Send + 'a>> {
    Box::pin(async move {
        ctrl.checkpoint().await?;
        if depth > 128 {
            out.notes
                .push(format!("«{p}»: слишком глубокая вложенность, пропущено"));
            return Ok(());
        }
        // ссылка на папку не раскрывается (нет циклов и неожиданных выходов за пределы дерева)
        if e.kind == EntryKind::Symlink && e.link_to_dir {
            if for_delete {
                out.units.push(Unit {
                    rel: rel.to_string(),
                    src: p.to_string(),
                    entry: e.clone(),
                });
                out.files += 1;
            } else {
                out.notes.push(format!("«{p}»: ссылка на папку пропущена"));
            }
            return Ok(());
        }
        out.units.push(Unit {
            rel: rel.to_string(),
            src: p.to_string(),
            entry: e.clone(),
        });
        if e.kind == EntryKind::Dir {
            let mut kids = src.list(p).await?;
            kids.sort_by(|a, b| a.name.cmp(&b.name));
            for k in kids {
                let (cp, cr) = (path::join(p, &k.name), format!("{rel}/{}", k.name));
                scan_one(src, &cp, &cr, &k, ctrl, out, depth + 1, for_delete).await?;
            }
        } else {
            out.bytes += e.size;
            out.files += 1;
        }
        Ok(())
    })
}

// ---------- копирование / перенос ----------

#[derive(Clone, Copy, Debug)]
pub struct CopyOptions {
    pub policy: ConflictPolicy,
    pub move_mode: bool,
    pub preserve_time: bool,
}

impl Default for CopyOptions {
    fn default() -> Self {
        CopyOptions {
            policy: ConflictPolicy::Ask,
            move_mode: false,
            preserve_time: true,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub files_done: usize,
    pub bytes_done: u64,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub notes: Vec<String>,
    pub cancelled: bool,
    /// каталоги назначения, где что-то изменилось (для обновления панелей)
    pub touched_dst: Vec<String>,
    pub touched_src: Vec<String>,
}

fn same_fs(a: &dyn FsSource, b: &dyn FsSource) -> bool {
    a.id() == b.id()
}

async fn exists(fs: &dyn FsSource, p: &str) -> Option<Entry> {
    fs.stat(p).await.ok()
}

async fn free_alt(fs: &dyn FsSource, dir: &str, name: &str) -> String {
    for n in 1..10_000 {
        let cand = path::join(dir, &path::alt_name(name, n));
        if exists(fs, &cand).await.is_none() {
            return cand;
        }
    }
    path::join(dir, &format!("{name}.{}", std::process::id()))
}

async fn copy_stream(
    r: &mut Reader,
    w: &mut Writer,
    ctrl: &JobControl,
    tr: &Mutex<Tracker>,
) -> FsResult<u64> {
    let mut buf = vec![0u8; CHUNK];
    let mut total = 0u64;
    loop {
        ctrl.checkpoint().await?;
        let n = r
            .read(&mut buf)
            .await
            .map_err(|e| FsError::other(format!("Ошибка чтения: {e}")))?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n])
            .await
            .map_err(|e| FsError::other(format!("Ошибка записи: {e}")))?;
        total += n as u64;
        tr.lock().unwrap().add_bytes(n as u64);
    }
    w.flush()
        .await
        .map_err(|e| FsError::other(format!("Ошибка записи: {e}")))?;
    w.shutdown()
        .await
        .map_err(|e| FsError::other(format!("Ошибка закрытия файла: {e}")))?;
    Ok(total)
}

#[allow(clippy::too_many_arguments)]
async fn copy_file(
    src: &dyn FsSource,
    sp: &str,
    dst: &dyn FsSource,
    dp: &str,
    e: &Entry,
    overwrite_existing: bool,
    opts: &CopyOptions,
    ctrl: &JobControl,
    tr: &Mutex<Tracker>,
) -> FsResult<()> {
    let tmp = format!("{dp}{PART_SUFFIX}");
    let mut r = src.open_read(sp, 0).await?;
    let mut w = dst.open_write(&tmp, 0, true).await?;
    let before = tr.lock().unwrap().snapshot().bytes_done;
    let copied = match copy_stream(&mut r, &mut w, ctrl, tr).await {
        Ok(n) => n,
        Err(err) => {
            drop(w);
            let _ = dst.remove_file(&tmp).await;
            let done_now = tr.lock().unwrap().snapshot().bytes_done;
            tr.lock()
                .unwrap()
                .sub_bytes(done_now.saturating_sub(before));
            return Err(err);
        }
    };
    drop(w);
    if copied != e.size && e.size != 0 {
        // источник мог измениться во время копирования — это не ошибка, но размер учитываем
        log::debug!(
            "размер {sp} изменился: ожидалось {}, прочитано {copied}",
            e.size
        );
    }
    if overwrite_existing {
        if let Err(err) = dst.remove_file(dp).await {
            if err.kind != ErrKind::NotFound {
                let _ = dst.remove_file(&tmp).await;
                return Err(err);
            }
        }
    }
    if let Err(err) = dst.rename(&tmp, dp).await {
        let _ = dst.remove_file(&tmp).await;
        return Err(err);
    }
    if opts.preserve_time && e.modified > 0 {
        let _ = dst.set_mtime(dp, e.modified).await;
    }
    match dst.stat(dp).await {
        Ok(d) if d.size != copied => Err(FsError::other(format!(
            "«{dp}»: размер после записи ({}) не совпал с прочитанным ({copied})",
            d.size
        ))),
        Ok(_) => Ok(()),
        Err(_) => Ok(()), // не все серверы отдают stat сразу; запись уже подтверждена
    }
}

/// Скопировать/перенести `roots` из `src` в папку `dst_dir` на `dst`.
#[allow(clippy::too_many_arguments)]
pub async fn run_copy(
    src: Arc<dyn FsSource>,
    roots: Vec<(String, Entry)>,
    dst: Arc<dyn FsSource>,
    dst_dir: String,
    opts: CopyOptions,
    resolver: Arc<dyn Resolver>,
    ctrl: JobControl,
    sink: Sink,
) -> Outcome {
    let mut out = Outcome::default();
    out.touched_dst.push(path::normalize(&dst_dir));
    let same = same_fs(src.as_ref(), dst.as_ref());
    let dst_dir = path::normalize(&dst_dir);

    // защита: папку нельзя копировать/переносить в саму себя
    if same {
        for (p, e) in &roots {
            if e.is_dir() && (path::is_inside(&dst_dir, p) || path::normalize(p) == dst_dir) {
                out.errors.push(format!(
                    "Нельзя скопировать папку «{}» внутрь самой себя",
                    e.name
                ));
                return out;
            }
        }
    }

    // быстрый путь переноса на той же ФС: переименование без копирования данных
    let mut work: Vec<(String, Entry)> = vec![];
    for (p, e) in roots {
        out.touched_src
            .push(path::parent(&p).unwrap_or_else(|| "/".into()));
        let target = path::join(&dst_dir, &e.name);
        if opts.move_mode
            && same
            && exists(dst.as_ref(), &target).await.is_none()
            && path::normalize(&p) != target
        {
            match dst.rename(&p, &target).await {
                Ok(()) => {
                    out.files_done += 1;
                    continue;
                }
                Err(err) => log::debug!("быстрый перенос не удался ({err}), копирую"),
            }
        }
        work.push((p, e));
    }
    if work.is_empty() {
        return out;
    }

    let plan = match scan(src.as_ref(), &work, &ctrl).await {
        Ok(s) => s,
        Err(e) => {
            if e.kind == ErrKind::Cancelled {
                out.cancelled = true;
            } else {
                out.errors.push(e.msg);
            }
            return out;
        }
    };
    out.notes.extend(plan.notes.clone());
    let tr = Mutex::new(Tracker::new(sink, plan.bytes, plan.files));
    let mut policy = opts.policy;
    let mut failed_prefixes: Vec<String> = vec![];
    let mut dir_dirty: HashSet<String> = HashSet::new(); // исходные папки, из которых что-то осталось
    let mut dirs_to_clean: Vec<String> = vec![];

    for u in &plan.units {
        if ctrl.checkpoint().await.is_err() {
            out.cancelled = true;
            break;
        }
        let dp = path::join(&dst_dir, &u.rel);
        let parent_src = path::parent(&u.src).unwrap_or_default();
        if failed_prefixes.iter().any(|f| path::is_inside(&dp, f)) {
            out.skipped += 1;
            dir_dirty.insert(parent_src);
            continue;
        }
        if u.entry.kind == EntryKind::Dir {
            match exists(dst.as_ref(), &dp).await {
                Some(d) if d.is_dir() => {}
                Some(_) => {
                    out.errors
                        .push(format!("«{dp}»: на месте папки существует файл"));
                    failed_prefixes.push(dp.clone());
                    dir_dirty.insert(parent_src);
                    continue;
                }
                None => {
                    if let Err(e) = dst.mkdir(&dp).await {
                        out.errors.push(e.msg);
                        failed_prefixes.push(dp.clone());
                        dir_dirty.insert(parent_src);
                        continue;
                    }
                    if opts.preserve_time && u.entry.modified > 0 {
                        // время папки лучше выставить после наполнения, но для простоты — сразу
                        let _ = dst.set_mtime(&dp, u.entry.modified).await;
                    }
                }
            }
            if opts.move_mode {
                dirs_to_clean.push(u.src.clone());
            }
            continue;
        }

        // файл
        tr.lock().unwrap().start_file(&u.entry.name);
        let mut target = dp.clone();
        let mut overwrite = false;
        if let Some(d) = exists(dst.as_ref(), &dp).await {
            if d.is_dir() {
                out.errors
                    .push(format!("«{dp}»: на месте файла существует папка"));
                out.skipped += 1;
                tr.lock().unwrap().add_bytes(u.entry.size);
                tr.lock().unwrap().file_done();
                dir_dirty.insert(parent_src);
                continue;
            }
            let same_file = same && path::normalize(&u.src) == dp;
            let mut decision = if same_file {
                Decision::KeepBoth
            } else {
                match policy {
                    ConflictPolicy::Overwrite => Decision::Overwrite,
                    ConflictPolicy::Skip => Decision::Skip,
                    ConflictPolicy::KeepBoth => Decision::KeepBoth,
                    ConflictPolicy::IfNewer => {
                        if u.entry.modified > d.modified {
                            Decision::Overwrite
                        } else {
                            Decision::Skip
                        }
                    }
                    ConflictPolicy::Ask => {
                        let (dec, all) = resolver
                            .resolve(Conflict {
                                path: dp.clone(),
                                name: u.entry.name.clone(),
                                src: u.entry.clone(),
                                dst: d.clone(),
                            })
                            .await;
                        if all {
                            policy = match dec {
                                Decision::Overwrite => ConflictPolicy::Overwrite,
                                Decision::Skip => ConflictPolicy::Skip,
                                Decision::KeepBoth => ConflictPolicy::KeepBoth,
                                Decision::Cancel => ConflictPolicy::Ask,
                            };
                        }
                        dec
                    }
                }
            };
            if decision == Decision::Cancel {
                out.cancelled = true;
                ctrl.cancel();
                break;
            }
            if decision == Decision::KeepBoth {
                target = free_alt(
                    dst.as_ref(),
                    &path::parent(&dp).unwrap_or_else(|| "/".into()),
                    &u.entry.name,
                )
                .await;
            }
            if decision == Decision::Skip {
                out.skipped += 1;
                tr.lock().unwrap().add_bytes(u.entry.size);
                tr.lock().unwrap().file_done();
                dir_dirty.insert(parent_src);
                continue;
            }
            overwrite = decision == Decision::Overwrite;
            let _ = &mut decision;
        }

        let res = if opts.move_mode && same {
            // тот же сервер: переименование вместо копирования данных
            let r = async {
                if overwrite {
                    dst.remove_file(&target).await?;
                }
                src.rename(&u.src, &target).await
            }
            .await;
            if r.is_ok() {
                tr.lock().unwrap().add_bytes(u.entry.size);
            }
            r
        } else {
            copy_file(
                src.as_ref(),
                &u.src,
                dst.as_ref(),
                &target,
                &u.entry,
                overwrite,
                &opts,
                &ctrl,
                &tr,
            )
            .await
        };
        match res {
            Ok(()) => {
                out.files_done += 1;
                out.bytes_done += u.entry.size;
                tr.lock().unwrap().file_done();
                if opts.move_mode && !same {
                    if let Err(e) = src.remove_file(&u.src).await {
                        out.errors
                            .push(format!("Скопировано, но не удалён источник: {}", e.msg));
                        dir_dirty.insert(parent_src);
                    }
                }
            }
            Err(e) if e.kind == ErrKind::Cancelled => {
                out.cancelled = true;
                break;
            }
            Err(e) => {
                out.errors.push(e.msg);
                dir_dirty.insert(parent_src);
                tr.lock().unwrap().add_bytes(u.entry.size);
                tr.lock().unwrap().file_done();
            }
        }
    }

    // перенос: убрать опустевшие исходные папки (от глубоких к корню)
    if opts.move_mode && !out.cancelled {
        for d in dirs_to_clean.iter().rev() {
            if dir_dirty
                .iter()
                .any(|x| path::normalize(x) == path::normalize(d) || path::is_inside(x, d))
            {
                continue;
            }
            if let Err(e) = src.remove_dir(d).await {
                if e.kind != ErrKind::NotEmpty {
                    out.errors.push(e.msg);
                }
            }
        }
    }
    let _ = tr.lock().unwrap().elapsed();
    out
}

// ---------- удаление ----------

pub async fn run_delete(
    src: Arc<dyn FsSource>,
    roots: Vec<(String, Entry)>,
    ctrl: JobControl,
    sink: Sink,
) -> Outcome {
    let mut out = Outcome::default();
    for (p, _) in &roots {
        out.touched_src
            .push(path::parent(p).unwrap_or_else(|| "/".into()));
    }
    let plan = match scan_mode(src.as_ref(), &roots, &ctrl, true).await {
        Ok(s) => s,
        Err(e) => {
            if e.kind == ErrKind::Cancelled {
                out.cancelled = true;
            } else {
                out.errors.push(e.msg);
            }
            return out;
        }
    };
    let tr = Mutex::new(Tracker::new(sink, plan.bytes, plan.units.len()));
    // файлы — вперёд, папки — от глубоких к корню
    let mut failed_dirs: Vec<String> = vec![];
    for u in plan.units.iter().filter(|u| u.entry.kind != EntryKind::Dir) {
        if ctrl.checkpoint().await.is_err() {
            out.cancelled = true;
            return out;
        }
        tr.lock().unwrap().start_file(&u.entry.name);
        match src.remove_file(&u.src).await {
            Ok(()) => out.files_done += 1,
            Err(e) => {
                out.errors.push(e.msg);
                failed_dirs.push(path::parent(&u.src).unwrap_or_default());
            }
        }
        tr.lock().unwrap().add_bytes(u.entry.size);
        tr.lock().unwrap().file_done();
    }
    for u in plan
        .units
        .iter()
        .rev()
        .filter(|u| u.entry.kind == EntryKind::Dir)
    {
        if ctrl.checkpoint().await.is_err() {
            out.cancelled = true;
            return out;
        }
        if failed_dirs
            .iter()
            .any(|f| path::normalize(f) == path::normalize(&u.src) || path::is_inside(f, &u.src))
        {
            continue; // внутри остались неудалённые файлы
        }
        tr.lock().unwrap().start_file(&u.entry.name);
        match src.remove_dir(&u.src).await {
            Ok(()) => out.files_done += 1,
            Err(e) => {
                out.errors.push(e.msg);
                failed_dirs.push(path::parent(&u.src).unwrap_or_default());
            }
        }
        tr.lock().unwrap().file_done();
    }
    out
}

/// Размер каталога: (байты, файлы, папки).
pub async fn dir_size(
    src: &dyn FsSource,
    root: &str,
    ctrl: &JobControl,
) -> FsResult<(u64, usize, usize)> {
    let e = src.stat(root).await?;
    if !e.is_dir() {
        return Ok((e.size, 1, 0));
    }
    let s = scan(src, &[(root.to_string(), e)], ctrl).await?;
    let dirs = s
        .units
        .iter()
        .filter(|u| u.entry.kind == EntryKind::Dir)
        .count()
        .saturating_sub(1);
    Ok((s.bytes, s.files, dirs))
}

/// Скопировать один файл в память (для просмотра): не более `limit` байт.
pub async fn read_head(src: &dyn FsSource, p: &str, limit: usize) -> FsResult<(Vec<u8>, bool)> {
    let mut r = src.open_read(p, 0).await?;
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let mut truncated = false;
    loop {
        let n = r
            .read(&mut chunk)
            .await
            .map_err(|e| FsError::other(format!("Ошибка чтения: {e}")))?;
        if n == 0 {
            break;
        }
        if buf.len() + n > limit {
            buf.extend_from_slice(&chunk[..limit - buf.len()]);
            truncated = true;
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Ok((buf, truncated))
}
