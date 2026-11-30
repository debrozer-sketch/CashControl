//! Очередь переносов: несколько заданий, параллелизм, пауза/отмена,
//! диалог конфликтов через события.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::oneshot;

use crate::transfer::*;
use crate::vfs::*;

pub type JobId = u64;
/// Канал ответа на вопрос о конфликте: (решение, «для всех»).
pub type ConflictTx = tokio::sync::oneshot::Sender<(Decision, bool)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Copy,
    Move,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Paused,
    Done,
    DoneWithErrors,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn is_finished(self) -> bool {
        matches!(
            self,
            JobState::Done | JobState::DoneWithErrors | JobState::Failed | JobState::Cancelled
        )
    }
}

pub struct JobSpec {
    pub kind: JobKind,
    pub src: Source,
    pub dst: Option<Source>,
    pub roots: Vec<(String, Entry)>,
    pub dst_dir: String,
    pub policy: ConflictPolicy,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct JobSnapshot {
    pub id: JobId,
    pub kind: JobKind,
    pub title: String,
    pub state: JobState,
    pub progress: Progress,
    pub errors: Vec<String>,
    pub notes: Vec<String>,
    pub src_label: String,
    pub dst_label: String,
}

/// Вопрос о конфликте имён; на него отвечает UI.
#[derive(Clone)]
pub struct ConflictTicket {
    tx: Arc<Mutex<Option<ConflictTx>>>,
}

impl ConflictTicket {
    pub fn answer(&self, d: Decision, all: bool) {
        if let Some(tx) = self.tx.lock().unwrap().take() {
            let _ = tx.send((d, all));
        }
    }
}

#[derive(Clone)]
pub enum QueueEvent {
    Changed(JobSnapshot),
    Finished(JobSnapshot, Outcome),
    Conflict {
        job: JobId,
        title: String,
        conflict: Conflict,
        ticket: ConflictTicket,
    },
}

struct Rec {
    spec: Option<JobSpec>,
    ctrl: JobControl,
    snap: JobSnapshot,
}

struct Inner {
    jobs: Mutex<Vec<Rec>>,
    next_id: Mutex<JobId>,
    sink: Arc<dyn Fn(QueueEvent) + Send + Sync>,
    max_parallel: AtomicUsize,
    rt: tokio::runtime::Handle,
}

#[derive(Clone)]
pub struct TransferQueue {
    inner: Arc<Inner>,
}

struct QueueResolver {
    sink: Arc<dyn Fn(QueueEvent) + Send + Sync>,
    job: JobId,
    title: String,
}

#[async_trait::async_trait]
impl Resolver for QueueResolver {
    async fn resolve(&self, c: Conflict) -> (Decision, bool) {
        let (tx, rx) = oneshot::channel();
        (self.sink)(QueueEvent::Conflict {
            job: self.job,
            title: self.title.clone(),
            conflict: c,
            ticket: ConflictTicket {
                tx: Arc::new(Mutex::new(Some(tx))),
            },
        });
        rx.await.unwrap_or((Decision::Cancel, false))
    }
}

impl TransferQueue {
    pub fn new(
        rt: tokio::runtime::Handle,
        sink: impl Fn(QueueEvent) + Send + Sync + 'static,
    ) -> Self {
        TransferQueue {
            inner: Arc::new(Inner {
                jobs: Mutex::new(vec![]),
                next_id: Mutex::new(1),
                sink: Arc::new(sink),
                max_parallel: AtomicUsize::new(2),
                rt,
            }),
        }
    }

    pub fn set_parallel(&self, n: usize) {
        self.inner.max_parallel.store(n.max(1), Ordering::SeqCst);
        self.pump();
    }

    pub fn enqueue(&self, spec: JobSpec) -> JobId {
        let id = {
            let mut n = self.inner.next_id.lock().unwrap();
            let id = *n;
            *n += 1;
            id
        };
        let snap = JobSnapshot {
            id,
            kind: spec.kind,
            title: spec.title.clone(),
            state: JobState::Queued,
            progress: Progress::default(),
            errors: vec![],
            notes: vec![],
            src_label: spec.src.label(),
            dst_label: spec.dst.as_ref().map(|d| d.label()).unwrap_or_default(),
        };
        self.inner.jobs.lock().unwrap().push(Rec {
            spec: Some(spec),
            ctrl: JobControl::new(),
            snap: snap.clone(),
        });
        (self.inner.sink)(QueueEvent::Changed(snap));
        self.pump();
        id
    }

    pub fn snapshots(&self) -> Vec<JobSnapshot> {
        self.inner
            .jobs
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.snap.clone())
            .collect()
    }

    pub fn active_count(&self) -> usize {
        self.inner
            .jobs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| !r.snap.state.is_finished())
            .count()
    }

    pub fn cancel(&self, id: JobId) {
        let mut cancel_now: Option<JobSnapshot> = None;
        {
            let mut g = self.inner.jobs.lock().unwrap();
            if let Some(r) = g.iter_mut().find(|r| r.snap.id == id) {
                r.ctrl.cancel();
                r.ctrl.resume();
                if r.snap.state == JobState::Queued {
                    r.spec = None;
                    r.snap.state = JobState::Cancelled;
                    cancel_now = Some(r.snap.clone());
                }
            }
        }
        if let Some(s) = cancel_now {
            (self.inner.sink)(QueueEvent::Finished(
                s,
                Outcome {
                    cancelled: true,
                    ..Default::default()
                },
            ));
        }
    }

    pub fn cancel_all(&self) {
        let ids: Vec<JobId> = self
            .inner
            .jobs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| !r.snap.state.is_finished())
            .map(|r| r.snap.id)
            .collect();
        for id in ids {
            self.cancel(id);
        }
    }

    pub fn pause(&self, id: JobId) {
        let snap = {
            let mut g = self.inner.jobs.lock().unwrap();
            g.iter_mut()
                .find(|r| r.snap.id == id && r.snap.state == JobState::Running)
                .map(|r| {
                    r.ctrl.pause();
                    r.snap.state = JobState::Paused;
                    r.snap.clone()
                })
        };
        if let Some(s) = snap {
            (self.inner.sink)(QueueEvent::Changed(s));
        }
    }

    pub fn resume(&self, id: JobId) {
        let snap = {
            let mut g = self.inner.jobs.lock().unwrap();
            g.iter_mut()
                .find(|r| r.snap.id == id && r.snap.state == JobState::Paused)
                .map(|r| {
                    r.ctrl.resume();
                    r.snap.state = JobState::Running;
                    r.snap.clone()
                })
        };
        if let Some(s) = snap {
            (self.inner.sink)(QueueEvent::Changed(s));
        }
    }

    /// Убрать завершённые задания из списка.
    pub fn clear_finished(&self) {
        self.inner
            .jobs
            .lock()
            .unwrap()
            .retain(|r| !r.snap.state.is_finished());
    }

    fn pump(&self) {
        loop {
            let next = {
                let mut g = self.inner.jobs.lock().unwrap();
                let running = g
                    .iter()
                    .filter(|r| matches!(r.snap.state, JobState::Running | JobState::Paused))
                    .count();
                if running >= self.inner.max_parallel.load(Ordering::SeqCst) {
                    return;
                }
                match g
                    .iter_mut()
                    .find(|r| r.snap.state == JobState::Queued && r.spec.is_some())
                {
                    Some(r) => {
                        r.snap.state = JobState::Running;
                        Some((
                            r.snap.id,
                            r.spec.take().unwrap(),
                            r.ctrl.clone(),
                            r.snap.clone(),
                        ))
                    }
                    None => return,
                }
            };
            let Some((id, spec, ctrl, snap)) = next else {
                return;
            };
            (self.inner.sink)(QueueEvent::Changed(snap));
            let q = self.clone();
            self.inner.rt.spawn(async move {
                q.run_job(id, spec, ctrl).await;
                q.pump();
            });
        }
    }

    async fn run_job(&self, id: JobId, spec: JobSpec, ctrl: JobControl) {
        let inner = self.inner.clone();
        let sink_progress: Arc<dyn Fn(Progress) + Send + Sync> = {
            let inner = inner.clone();
            Arc::new(move |p: Progress| {
                let snap = {
                    let mut g = inner.jobs.lock().unwrap();
                    g.iter_mut().find(|r| r.snap.id == id).map(|r| {
                        r.snap.progress = p;
                        r.snap.clone()
                    })
                };
                if let Some(s) = snap {
                    (inner.sink)(QueueEvent::Changed(s));
                }
            })
        };
        let outcome = match spec.kind {
            JobKind::Delete => {
                run_delete(
                    spec.src.clone(),
                    spec.roots.clone(),
                    ctrl.clone(),
                    sink_progress,
                )
                .await
            }
            JobKind::Copy | JobKind::Move => {
                let Some(dst) = spec.dst.clone() else {
                    return;
                };
                let resolver = Arc::new(QueueResolver {
                    sink: inner.sink.clone(),
                    job: id,
                    title: spec.title.clone(),
                });
                run_copy(
                    spec.src.clone(),
                    spec.roots.clone(),
                    dst,
                    spec.dst_dir.clone(),
                    CopyOptions {
                        policy: spec.policy,
                        move_mode: spec.kind == JobKind::Move,
                        preserve_time: true,
                    },
                    resolver,
                    ctrl.clone(),
                    sink_progress,
                )
                .await
            }
        };
        let state = if outcome.cancelled || ctrl.is_cancelled() {
            JobState::Cancelled
        } else if !outcome.errors.is_empty() {
            if outcome.files_done > 0 {
                JobState::DoneWithErrors
            } else {
                JobState::Failed
            }
        } else {
            JobState::Done
        };
        let snap = {
            let mut g = inner.jobs.lock().unwrap();
            g.iter_mut().find(|r| r.snap.id == id).map(|r| {
                r.snap.state = state;
                r.snap.errors = outcome.errors.clone();
                r.snap.notes = outcome.notes.clone();
                if state == JobState::Done {
                    r.snap.progress.bytes_done = r.snap.progress.bytes_total;
                    r.snap.progress.files_done = r.snap.progress.files_total;
                    r.snap.progress.speed = 0.0;
                    r.snap.progress.eta = None;
                }
                r.snap.clone()
            })
        };
        if let Some(s) = snap {
            (inner.sink)(QueueEvent::Finished(s, outcome));
        }
    }
}
