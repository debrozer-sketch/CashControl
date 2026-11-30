//! Драйвер PostgreSQL: реэкспорт общего `cc_db::DbSession` (волна 0)
//! плюс обвязка фоновых задач вьюера (аналог `workers.py::_ConnFactory`).
//!
//! Раньше здесь жил собственный драйвер на tokio-postgres; теперь
//! сессия, таймауты и CancelRequest — в cc-db (одна реализация на всё
//! приложение), а модуль держит только вьюверную прослойку: фабрику
//! соединений, синхронный `Conn` для фоновых потоков и `spawn_job`.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use tokio::runtime::Runtime;

use cc_db::DbError as KernelError;

pub use cc_db::decode::{CONNECT_TIMEOUT_S, SESSION_TIMEZONE, STATEMENT_TIMEOUT_MS};
pub use cc_db::{DbSession, QueryFull};

/// `_DbError`: доменная ошибка (текст уже «человеческий»).
#[derive(Debug, Clone)]
pub struct DbError(pub String);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DbError {}

impl From<KernelError> for DbError {
    fn from(e: KernelError) -> Self {
        DbError(e.to_string())
    }
}

pub type DbResult<T> = Result<T, DbError>;

/// `_ConnFactory`.
#[derive(Clone)]
pub struct ConnFactory {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub passwords: Vec<String>,
    pub database: String,
}

impl ConnFactory {
    pub fn new(
        host: &str,
        port: u16,
        user: &str,
        passwords: Vec<String>,
        database: Option<&str>,
    ) -> Self {
        ConnFactory {
            host: host.into(),
            port,
            user: user.into(),
            passwords,
            database: database
                .filter(|d| !d.is_empty())
                .unwrap_or("postgres")
                .into(),
        }
    }

    pub fn session(&self, db: &str) -> Arc<DbSession> {
        Arc::new(DbSession::new(
            &self.host,
            self.port,
            &self.user,
            db,
            Duration::from_secs_f64(CONNECT_TIMEOUT_S),
            Duration::from_millis(STATEMENT_TIMEOUT_MS),
        ))
    }

    /// `_ConnFactory.connect`: connect + `SET TimeZone`; ошибка -> `DbError`.
    pub async fn connect(&self, database: Option<&str>) -> DbResult<Arc<DbSession>> {
        let db = database
            .filter(|d| !d.is_empty())
            .unwrap_or(&self.database)
            .to_string();
        let sess = self.session(&db);
        let wrap = |e: DbError| {
            DbError(format!(
                "Нет соединения с {}@{}:{}/{}: {}",
                self.user, self.host, self.port, db, e.0
            ))
        };
        if let Err(e) = sess.connect(&self.passwords).await {
            sess.disconnect().await;
            return Err(wrap(e.into()));
        }
        if let Err(e) = sess
            .batch_execute(&format!("SET TimeZone='{SESSION_TIMEZONE}'"))
            .await
        {
            sess.disconnect().await;
            return Err(wrap(e.into()));
        }
        Ok(sess)
    }
}

/// Синхронное соединение для задач фонового потока.
pub struct Conn<'a> {
    pub sess: Arc<DbSession>,
    rt: &'a Runtime,
    cancelled: &'a AtomicBool,
}

impl<'a> Conn<'a> {
    pub fn new(sess: Arc<DbSession>, rt: &'a Runtime, cancelled: &'a AtomicBool) -> Self {
        Conn {
            sess,
            rt,
            cancelled,
        }
    }
    /// `worker.isInterruptionRequested()`.
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
    pub fn query_full(&self, sql: &str, params: &[Option<String>]) -> DbResult<QueryFull> {
        self.rt
            .block_on(self.sess.query_full(sql, params))
            .map_err(DbError::from)
    }
    pub fn query(&self, sql: &str) -> DbResult<QueryFull> {
        self.query_full(sql, &[])
    }
    pub fn execute_params(&self, sql: &str, params: &[Option<String>]) -> DbResult<u64> {
        self.rt
            .block_on(self.sess.execute_params(sql, params))
            .map_err(DbError::from)
    }
    pub fn batch_execute(&self, sql: &str) -> DbResult<()> {
        self.rt
            .block_on(self.sess.batch_execute(sql))
            .map_err(DbError::from)
    }
}

/// Дескриптор фоновой задачи (`_Worker`). `cancel()` не блокирует поток UI
/// (исправление W4/P14): флаг + CancelRequest из отдельного потока.
#[derive(Clone)]
pub struct JobHandle {
    cancelled: Arc<AtomicBool>,
    session: Arc<Mutex<Option<Arc<DbSession>>>>,
    finished: Arc<AtomicBool>,
}

impl JobHandle {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let s = self.session.lock().unwrap().clone();
        if let Some(s) = s {
            std::thread::spawn(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    let _ = rt.block_on(s.cancel_running());
                }
            });
        }
    }
    pub fn is_running(&self) -> bool {
        !self.finished.load(Ordering::SeqCst)
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Запуск фоновой задачи: новый поток, своё соединение, `work(conn)`, затем
/// `deliver(result)` — только если задачу не отменили (`_Worker.run`).
pub fn spawn_job<T, W, D>(
    factory: ConnFactory,
    database: Option<String>,
    work: W,
    deliver: D,
) -> JobHandle
where
    T: Send + 'static,
    W: FnOnce(&Conn) -> DbResult<T> + Send + 'static,
    D: FnOnce(Result<T, String>) + Send + 'static,
{
    let handle = JobHandle {
        cancelled: Arc::new(AtomicBool::new(false)),
        session: Arc::new(Mutex::new(None)),
        finished: Arc::new(AtomicBool::new(false)),
    };
    let h = handle.clone();
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                h.finished.store(true, Ordering::SeqCst);
                deliver(Err(e.to_string()));
                return;
            }
        };
        let outcome: Result<T, String> = (|| {
            let sess = rt
                .block_on(factory.connect(database.as_deref()))
                .map_err(|e| e.0)?;
            *h.session.lock().unwrap() = Some(sess.clone());
            let conn = Conn::new(sess.clone(), &rt, &h.cancelled);
            let r = work(&conn).map_err(|e| e.0);
            rt.block_on(sess.disconnect());
            *h.session.lock().unwrap() = None;
            r
        })();
        h.finished.store(true, Ordering::SeqCst);
        if !h.cancelled.load(Ordering::SeqCst) {
            deliver(outcome);
        }
    });
    handle
}
