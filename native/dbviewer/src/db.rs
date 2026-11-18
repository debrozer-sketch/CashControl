//! Драйвер PostgreSQL (аналог `cc_db::DbSession` + `workers.py::_ConnFactory`).
//!
//! API сознательно повторяет cc-db (`connect(&[String])`, `query_full`,
//! `execute_params`, `batch_execute`, `cancel_running`, `disconnect`), чтобы
//! при интеграции в cc-app этот модуль заменялся реэкспортом `cc_db`.
//! Значения декодируются из бинарного протокола вручную: так различимы
//! numeric/date/time/timestamp/json/массивы (волна 0 спецификации, R5).

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use chrono::{Duration as ChronoDuration, NaiveDate, NaiveTime};
use postgres_types::{FromSql, Kind as PgKind, Type};
use serde_json::Value;
use tokio::runtime::Runtime;
use tokio_postgres::{Client, Config, NoTls};

use crate::format::{fmt, hex, human_msg, human_pg};
use crate::value::CellValue;

/// Серверный/клиентский лимит запроса (workers.py::STATEMENT_TIMEOUT_MS).
pub const STATEMENT_TIMEOUT_MS: u64 = 120_000;
/// Зона сессии (workers.py::SESSION_TIMEZONE).
pub const SESSION_TIMEZONE: &str = "UTC";
pub const CONNECT_TIMEOUT_S: f64 = 5.0;

/// `_DbError`: доменная ошибка (текст уже «человеческий»).
#[derive(Debug, Clone)]
pub struct DbError(pub String);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DbError {}

impl From<tokio_postgres::Error> for DbError {
    fn from(e: tokio_postgres::Error) -> Self {
        DbError(human_pg(&e))
    }
}

pub type DbResult<T> = Result<T, DbError>;

#[derive(Debug, Clone)]
pub struct QueryFull {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<CellValue>>,
    pub affected: u64,
}

pub struct DbSession {
    host: String,
    port: u16,
    user: String,
    database: String,
    connect_timeout: Duration,
    query_timeout: Duration,
    client: Mutex<Option<Arc<Client>>>,
}

impl DbSession {
    pub fn new(
        host: &str,
        port: u16,
        user: &str,
        database: &str,
        connect_timeout: Duration,
        query_timeout: Duration,
    ) -> Self {
        DbSession {
            host: host.into(),
            port,
            user: user.into(),
            database: database.into(),
            connect_timeout,
            query_timeout,
            client: Mutex::new(None),
        }
    }

    fn client(&self) -> DbResult<Arc<Client>> {
        self.client
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| DbError("нет соединения".into()))
    }

    pub fn is_connected(&self) -> bool {
        self.client.lock().unwrap().as_ref().is_some_and(|c| !c.is_closed())
    }

    /// Идемпотентен; пароли перебираются до первого успешного
    /// (SQLSTATE 28P01 -> следующий).
    pub async fn connect(&self, passwords: &[String]) -> DbResult<()> {
        if self.is_connected() {
            return Ok(());
        }
        let candidates: Vec<Option<&str>> = if passwords.is_empty() {
            vec![None]
        } else {
            passwords.iter().map(|p| Some(p.as_str())).collect()
        };
        let mut last: Option<DbError> = None;
        for pw in candidates {
            let mut cfg = Config::new();
            cfg.host(&self.host)
                .port(self.port)
                .user(&self.user)
                .dbname(&self.database)
                .application_name("CashControl DB viewer");
            if let Some(p) = pw {
                cfg.password(p);
            }
            let res = tokio::time::timeout(self.connect_timeout, cfg.connect(NoTls)).await;
            match res {
                Err(_) => return Err(DbError("таймаут подключения".into())),
                Ok(Err(e)) => {
                    let invalid_pw = e
                        .code()
                        .is_some_and(|c| *c == tokio_postgres::error::SqlState::INVALID_PASSWORD);
                    last = Some(DbError::from(e));
                    if invalid_pw {
                        continue;
                    }
                    return Err(last.unwrap());
                }
                Ok(Ok((client, connection))) => {
                    tokio::spawn(async move {
                        let _ = connection.await;
                    });
                    *self.client.lock().unwrap() = Some(Arc::new(client));
                    return Ok(());
                }
            }
        }
        Err(last.unwrap_or_else(|| DbError("неверный пароль".into())))
    }

    async fn with_timeout<T>(
        &self,
        fut: impl std::future::Future<Output = Result<T, tokio_postgres::Error>>,
    ) -> DbResult<T> {
        match tokio::time::timeout(self.query_timeout, fut).await {
            Err(_) => {
                self.cancel_running().await;
                Err(DbError("таймаут запроса".into()))
            }
            Ok(r) => r.map_err(DbError::from),
        }
    }

    pub async fn query_full(&self, sql: &str, params: &[Option<String>]) -> DbResult<QueryFull> {
        let client = self.client()?;
        let stmt = self.with_timeout(client.prepare(sql)).await?;
        let columns: Vec<String> = stmt.columns().iter().map(|c| c.name().to_string()).collect();
        let refs = param_refs(params);
        if columns.is_empty() {
            let affected = self.with_timeout(client.execute(&stmt, &refs)).await?;
            return Ok(QueryFull { columns, rows: vec![], affected });
        }
        let rows = self.with_timeout(client.query(&stmt, &refs)).await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let mut line = Vec::with_capacity(columns.len());
            for i in 0..columns.len() {
                let raw: Option<Raw> = r.try_get(i).map_err(DbError::from)?;
                line.push(match raw {
                    None => CellValue::Null,
                    Some(Raw(b)) => decode(r.columns()[i].type_(), b),
                });
            }
            out.push(line);
        }
        let affected = out.len() as u64;
        Ok(QueryFull { columns, rows: out, affected })
    }

    pub async fn execute_params(&self, sql: &str, params: &[Option<String>]) -> DbResult<u64> {
        let client = self.client()?;
        let stmt = self.with_timeout(client.prepare(sql)).await?;
        let refs = param_refs(params);
        self.with_timeout(client.execute(&stmt, &refs)).await
    }

    /// Simple-протокол: несколько команд, результат не возвращается.
    pub async fn batch_execute(&self, sql: &str) -> DbResult<()> {
        let client = self.client()?;
        self.with_timeout(client.batch_execute(sql)).await
    }

    /// CancelRequest: рвёт текущий запрос, соединение живёт.
    pub async fn cancel_running(&self) {
        let client = self.client.lock().unwrap().clone();
        if let Some(c) = client {
            let tok = c.cancel_token();
            let _ = tokio::time::timeout(Duration::from_secs(5), tok.cancel_query(NoTls)).await;
        }
    }

    pub fn disconnect(&self) {
        self.client.lock().unwrap().take();
    }

    pub async fn server_version(&self) -> DbResult<String> {
        let r = self.query_full("SELECT version()", &[]).await?;
        Ok(r.rows.first().and_then(|r| r.first()).map(|v| v.as_str()).unwrap_or_default())
    }
}

fn param_refs(params: &[Option<String>]) -> Vec<&(dyn tokio_postgres::types::ToSql + Sync)> {
    params
        .iter()
        .map(|p| p as &(dyn tokio_postgres::types::ToSql + Sync))
        .collect()
}

// ---------- декодирование бинарных значений ----------

struct Raw<'a>(&'a [u8]);

impl<'a> FromSql<'a> for Raw<'a> {
    fn from_sql(_: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Raw(raw))
    }
    fn accepts(_: &Type) -> bool {
        true
    }
}

fn be_i16(b: &[u8]) -> i16 {
    i16::from_be_bytes([b[0], b[1]])
}
fn be_i32(b: &[u8]) -> i32 {
    i32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
fn be_i64(b: &[u8]) -> i64 {
    i64::from_be_bytes(b[..8].try_into().unwrap())
}

fn pg_epoch() -> NaiveDate {
    NaiveDate::from_ymd_opt(2000, 1, 1).unwrap()
}

/// numeric (base-10000) -> `str(Decimal)`.
pub fn decode_numeric(b: &[u8]) -> String {
    if b.len() < 8 {
        return String::new();
    }
    let nd = be_i16(&b[0..2]) as i32;
    let weight = be_i16(&b[2..4]) as i32;
    let sign = u16::from_be_bytes([b[4], b[5]]);
    let dscale = be_i16(&b[6..8]).max(0) as usize;
    match sign {
        0xC000 => return "NaN".into(),
        0xD000 => return "Infinity".into(),
        0xF000 => return "-Infinity".into(),
        _ => {}
    }
    let digit = |i: i32| -> u16 {
        if i >= 0 && i < nd {
            let o = 8 + (i as usize) * 2;
            u16::from_be_bytes([b[o], b[o + 1]])
        } else {
            0
        }
    };
    let mut s = String::new();
    if sign == 0x4000 {
        s.push('-');
    }
    if weight < 0 {
        s.push('0');
    } else {
        for i in 0..=weight {
            if i == 0 {
                s.push_str(&digit(i).to_string());
            } else {
                s.push_str(&format!("{:04}", digit(i)));
            }
        }
    }
    if dscale > 0 {
        s.push('.');
        let mut frac = String::new();
        let mut i = weight + 1;
        while frac.len() < dscale {
            frac.push_str(&format!("{:04}", digit(i)));
            i += 1;
        }
        s.push_str(&frac[..dscale]);
    }
    s
}

fn text_or_bytes(raw: &[u8]) -> CellValue {
    match std::str::from_utf8(raw) {
        Ok(s) => CellValue::Text(s.to_string()),
        Err(_) => CellValue::Bytes(raw.to_vec()),
    }
}

fn to_json(v: CellValue) -> Value {
    match v {
        CellValue::Null => Value::Null,
        CellValue::Bool(b) => Value::Bool(b),
        CellValue::Int(i) => Value::from(i),
        CellValue::Float(f) => serde_json::Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null),
        CellValue::Decimal(s) => serde_json::from_str::<Value>(&s).unwrap_or(Value::String(s)),
        CellValue::Json(j) => j,
        other => Value::String(fmt(&other)),
    }
}

fn interval_text(b: &[u8]) -> String {
    let micros = be_i64(&b[0..8]);
    let days = be_i32(&b[8..12]);
    let months = be_i32(&b[12..16]);
    let mut parts = vec![];
    let (y, m) = (months / 12, months % 12);
    if y != 0 {
        parts.push(format!("{y} year{}", if y.abs() == 1 { "" } else { "s" }));
    }
    if m != 0 {
        parts.push(format!("{m} mon{}", if m.abs() == 1 { "" } else { "s" }));
    }
    if days != 0 {
        parts.push(format!("{days} day{}", if days.abs() == 1 { "" } else { "s" }));
    }
    if micros != 0 || parts.is_empty() {
        let neg = micros < 0;
        let a = micros.abs();
        let (h, rem) = (a / 3_600_000_000, a % 3_600_000_000);
        let (mi, rem) = (rem / 60_000_000, rem % 60_000_000);
        let (s, us) = (rem / 1_000_000, rem % 1_000_000);
        let mut t = format!("{}{:02}:{:02}:{:02}", if neg { "-" } else { "" }, h, mi, s);
        if us != 0 {
            t.push_str(&format!(".{us:06}").trim_end_matches('0').to_string());
        }
        parts.push(t);
    }
    parts.join(" ")
}

fn decode_array(raw: &[u8]) -> CellValue {
    if raw.len() < 12 {
        return CellValue::Json(Value::Array(vec![]));
    }
    let ndim = be_i32(&raw[0..4]) as usize;
    let elem_oid = u32::from_be_bytes(raw[8..12].try_into().unwrap());
    let elem_ty = Type::from_oid(elem_oid);
    let mut pos = 12;
    let mut dims = vec![];
    for _ in 0..ndim {
        dims.push(be_i32(&raw[pos..pos + 4]).max(0) as usize);
        pos += 8;
    }
    fn build(
        raw: &[u8],
        pos: &mut usize,
        dims: &[usize],
        ty: &Option<Type>,
    ) -> Value {
        let mut out = Vec::with_capacity(dims[0]);
        for _ in 0..dims[0] {
            if dims.len() > 1 {
                out.push(build(raw, pos, &dims[1..], ty));
            } else {
                let len = be_i32(&raw[*pos..*pos + 4]);
                *pos += 4;
                if len < 0 {
                    out.push(Value::Null);
                } else {
                    let l = len as usize;
                    let el = &raw[*pos..*pos + l];
                    *pos += l;
                    out.push(match ty {
                        Some(t) => to_json(decode(t, el)),
                        None => to_json(text_or_bytes(el)),
                    });
                }
            }
        }
        Value::Array(out)
    }
    if ndim == 0 {
        return CellValue::Json(Value::Array(vec![]));
    }
    CellValue::Json(build(raw, &mut pos, &dims, &elem_ty))
}

/// Бинарное значение -> `CellValue` по типу колонки.
pub fn decode(ty: &Type, raw: &[u8]) -> CellValue {
    // защита от обрезанных данных: любая паника декодера -> текст/байты
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode_inner(ty, raw)));
    r.unwrap_or_else(|_| text_or_bytes(raw))
}

fn decode_inner(ty: &Type, raw: &[u8]) -> CellValue {
    if let PgKind::Array(_) = ty.kind() {
        return decode_array(raw);
    }
    if let PgKind::Domain(inner) = ty.kind() {
        return decode(inner, raw);
    }
    if let PgKind::Enum(_) = ty.kind() {
        return text_or_bytes(raw);
    }
    match *ty {
        Type::BOOL => CellValue::Bool(raw[0] != 0),
        Type::INT2 => CellValue::Int(be_i16(raw) as i64),
        Type::INT4 => CellValue::Int(be_i32(raw) as i64),
        Type::INT8 => CellValue::Int(be_i64(raw)),
        Type::OID => CellValue::Int(u32::from_be_bytes(raw[..4].try_into().unwrap()) as i64),
        Type::FLOAT4 => {
            let f = f32::from_be_bytes(raw[..4].try_into().unwrap());
            // psycopg2 разбирал текст float4out: кратчайшее десятичное
            CellValue::Float(f.to_string().parse::<f64>().unwrap_or(f as f64))
        }
        Type::FLOAT8 => CellValue::Float(f64::from_be_bytes(raw[..8].try_into().unwrap())),
        Type::NUMERIC => CellValue::Decimal(decode_numeric(raw)),
        Type::MONEY => {
            let c = be_i64(raw);
            CellValue::Text(format!("{}{}.{:02}", if c < 0 { "-" } else { "" }, c.abs() / 100, c.abs() % 100))
        }
        Type::BYTEA => CellValue::Bytes(raw.to_vec()),
        Type::JSON => match serde_json::from_slice::<Value>(raw) {
            Ok(v) => json_cell(v),
            Err(_) => text_or_bytes(raw),
        },
        Type::JSONB => match serde_json::from_slice::<Value>(raw.get(1..).unwrap_or(&[])) {
            Ok(v) => json_cell(v),
            Err(_) => text_or_bytes(raw),
        },
        Type::DATE => {
            let d = be_i32(raw);
            match i32::MAX == d || i32::MIN == d {
                true => CellValue::Text(if d > 0 { "infinity" } else { "-infinity" }.into()),
                false => pg_epoch()
                    .checked_add_signed(ChronoDuration::days(d as i64))
                    .map(CellValue::Date)
                    .unwrap_or_else(|| CellValue::Text(format!("date({d})"))),
            }
        }
        Type::TIME => {
            let us = be_i64(raw);
            NaiveTime::from_num_seconds_from_midnight_opt(
                (us / 1_000_000) as u32,
                ((us % 1_000_000) * 1000) as u32,
            )
            .map(CellValue::Time)
            .unwrap_or(CellValue::Text(us.to_string()))
        }
        Type::TIMETZ => {
            let us = be_i64(&raw[0..8]);
            let zone = be_i32(&raw[8..12]); // секунды к западу от UTC
            let t = NaiveTime::from_num_seconds_from_midnight_opt((us / 1_000_000) as u32, 0)
                .map(|t| t.format("%H:%M:%S").to_string())
                .unwrap_or_default();
            let off = -zone;
            CellValue::Text(format!(
                "{t}{}{:02}:{:02}",
                if off < 0 { '-' } else { '+' },
                off.abs() / 3600,
                (off.abs() % 3600) / 60
            ))
        }
        Type::TIMESTAMP | Type::TIMESTAMPTZ => {
            let us = be_i64(raw);
            if us == i64::MAX {
                return CellValue::Text("infinity".into());
            }
            if us == i64::MIN {
                return CellValue::Text("-infinity".into());
            }
            pg_epoch()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .checked_add_signed(ChronoDuration::microseconds(us))
                .map(CellValue::Timestamp)
                .unwrap_or_else(|| CellValue::Text(format!("timestamp({us})")))
        }
        Type::INTERVAL => CellValue::Text(interval_text(raw)),
        Type::UUID => {
            let h = hex(raw);
            CellValue::Text(format!(
                "{}-{}-{}-{}-{}",
                &h[0..8],
                &h[8..12],
                &h[12..16],
                &h[16..20],
                &h[20..32]
            ))
        }
        Type::INET | Type::CIDR => {
            let (fam, bits, is_cidr, n) = (raw[0], raw[1], raw[2], raw[3] as usize);
            let a = &raw[4..4 + n];
            let addr = if fam == 2 {
                std::net::Ipv4Addr::new(a[0], a[1], a[2], a[3]).to_string()
            } else {
                let mut o = [0u8; 16];
                o.copy_from_slice(&a[..16]);
                std::net::Ipv6Addr::from(o).to_string()
            };
            let max = if fam == 2 { 32 } else { 128 };
            if is_cidr == 0 && bits == max {
                CellValue::Text(addr)
            } else {
                CellValue::Text(format!("{addr}/{bits}"))
            }
        }
        Type::MACADDR => CellValue::Text(
            raw.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":"),
        ),
        Type::CHAR => CellValue::Text((raw[0] as char).to_string()),
        _ => text_or_bytes(raw),
    }
}

/// python: json/jsonb-скаляры приходили как str/int/bool, null -> None.
fn json_cell(v: Value) -> CellValue {
    match v {
        Value::Null => CellValue::Null,
        Value::Bool(b) => CellValue::Bool(b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => CellValue::Int(i),
            None => CellValue::Decimal(n.to_string()),
        },
        Value::String(s) => CellValue::Text(s),
        other => CellValue::Json(other),
    }
}

// ---------- фабрика соединений и синхронная обвязка для фоновых задач ----------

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
    pub fn new(host: &str, port: u16, user: &str, passwords: Vec<String>, database: Option<&str>) -> Self {
        ConnFactory {
            host: host.into(),
            port,
            user: user.into(),
            passwords,
            database: database.filter(|d| !d.is_empty()).unwrap_or("postgres").into(),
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
        let db = database.filter(|d| !d.is_empty()).unwrap_or(&self.database).to_string();
        let sess = self.session(&db);
        let wrap = |e: DbError| {
            DbError(format!(
                "Нет соединения с {}@{}:{}/{}: {}",
                self.user, self.host, self.port, db, e.0
            ))
        };
        if let Err(e) = sess.connect(&self.passwords).await {
            sess.disconnect();
            return Err(wrap(e));
        }
        if let Err(e) = sess.batch_execute(&format!("SET TimeZone='{SESSION_TIMEZONE}'")).await {
            sess.disconnect();
            return Err(wrap(e));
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
        Conn { sess, rt, cancelled }
    }
    /// `worker.isInterruptionRequested()`.
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
    pub fn query_full(&self, sql: &str, params: &[Option<String>]) -> DbResult<QueryFull> {
        self.rt.block_on(self.sess.query_full(sql, params))
    }
    pub fn query(&self, sql: &str) -> DbResult<QueryFull> {
        self.query_full(sql, &[])
    }
    pub fn execute_params(&self, sql: &str, params: &[Option<String>]) -> DbResult<u64> {
        self.rt.block_on(self.sess.execute_params(sql, params))
    }
    pub fn batch_execute(&self, sql: &str) -> DbResult<()> {
        self.rt.block_on(self.sess.batch_execute(sql))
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
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    rt.block_on(s.cancel_running());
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
pub fn spawn_job<T, W, D>(factory: ConnFactory, database: Option<String>, work: W, deliver: D) -> JobHandle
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
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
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
            let r = work(&conn).map_err(|e| human_msg(&e.0, "Error"));
            sess.disconnect();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn num(ndigits: i16, weight: i16, sign: u16, dscale: i16, digits: &[u16]) -> Vec<u8> {
        let mut v = vec![];
        v.extend(ndigits.to_be_bytes());
        v.extend(weight.to_be_bytes());
        v.extend(sign.to_be_bytes());
        v.extend(dscale.to_be_bytes());
        for d in digits {
            v.extend(d.to_be_bytes());
        }
        v
    }

    #[test]
    fn numeric_decoding() {
        assert_eq!(decode_numeric(&num(2, 0, 0, 2, &[12, 5000])), "12.50");
        assert_eq!(decode_numeric(&num(1, 0, 0x4000, 0, &[7])), "-7");
        assert_eq!(decode_numeric(&num(2, 1, 0, 0, &[1, 2345])), "12345");
        assert_eq!(decode_numeric(&num(1, -1, 0, 4, &[123])), "0.0123");
        assert_eq!(decode_numeric(&num(0, 0, 0, 2, &[])), "0.00");
        assert_eq!(decode_numeric(&num(1, 1, 0, 0, &[3])), "30000");
        assert_eq!(decode_numeric(&num(0, 0, 0xC000, 0, &[])), "NaN");
    }

    #[test]
    fn scalar_decoding() {
        assert_eq!(decode(&Type::INT4, &5i32.to_be_bytes()), CellValue::Int(5));
        assert_eq!(decode(&Type::BOOL, &[1]), CellValue::Bool(true));
        assert_eq!(decode(&Type::TEXT, "привет".as_bytes()), CellValue::Text("привет".into()));
        assert_eq!(
            decode(&Type::FLOAT4, &0.1f32.to_be_bytes()),
            CellValue::Float(0.1)
        );
        let d = decode(&Type::DATE, &366i32.to_be_bytes());
        assert_eq!(fmt(&d), "2001-01-01");
        let ts = decode(&Type::TIMESTAMP, &(86_400_000_000i64).to_be_bytes());
        assert_eq!(fmt(&ts), "2000-01-02 00:00:00");
        let uuid = decode(&Type::UUID, &[0x12u8; 16]);
        assert_eq!(fmt(&uuid), "12121212-1212-1212-1212-121212121212");
        let j = decode(&Type::JSONB, b"\x01{\"a\": [1, 2]}");
        assert_eq!(fmt(&j), r#"{"a": [1, 2]}"#);
    }

    #[test]
    fn array_decoding() {
        // int4[] {1,NULL,3}
        let mut b = vec![];
        b.extend(1i32.to_be_bytes()); // ndim
        b.extend(1i32.to_be_bytes()); // has null
        b.extend(23u32.to_be_bytes()); // int4
        b.extend(3i32.to_be_bytes()); // dim len
        b.extend(1i32.to_be_bytes()); // lbound
        for v in [Some(1i32), None, Some(3)] {
            match v {
                Some(x) => {
                    b.extend(4i32.to_be_bytes());
                    b.extend(x.to_be_bytes());
                }
                None => b.extend((-1i32).to_be_bytes()),
            }
        }
        assert_eq!(fmt(&decode(&Type::INT4_ARRAY, &b)), "[1, null, 3]");
    }
}
