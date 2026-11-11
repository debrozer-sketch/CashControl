//! DB-сессия: порт transport/db.rs прототипа с правками аудита.
//!
//! Отличия от прототипа: QueryTimeout — отдельный вариант (фасад не
//! матчит подстрокой), is_connected честный (!Client::is_closed()),
//! query на таймауте шлёт CancelRequest через cancel_token — соединение
//! остаётся живым (паритет asyncpg), сериализация запросов — обязанность
//! фасада (cancel_token точен только при одном запросе в полёте).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use thiserror::Error;
use tokio_postgres::{Client, NoTls, Row};
use zeroize::Zeroizing;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("Аутентификация не прошла после {attempts} попыток: {reason}")]
    AuthFailed { attempts: usize, reason: String },
    #[error("Таймаут подключения к БД {host}:{port}/{database}")]
    ConnectTimeout {
        host: String,
        port: u16,
        database: String,
    },
    #[error("Таймаут запроса к БД")]
    QueryTimeout,
    #[error("Сервер БД вернул ошибку: {0}")]
    Server(String),
    #[error("Соединение с БД потеряно: {0}")]
    Closed(String),
}

/// Код неверного пароля: перебор продолжается.
const SQLSTATE_INVALID_PASSWORD: &str = "28P01";

fn describe(err: &tokio_postgres::Error) -> String {
    match err.as_db_error() {
        Some(db) => format!("{} {}", db.code().code(), db.message()),
        None => err.to_string(),
    }
}

/// Python-совместимое значение ячейки.
#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
}

/// Числовая строка numeric-колонки: бинарный формат Postgres —
/// base-10000 разряды + вес + знак + dscale. Паритет str(Decimal)
/// psycopg2 (единиц масштаба — dscale, даже нулевые хвосты).
#[derive(Debug)]
struct NumStr(String);

impl<'a> tokio_postgres::types::FromSql<'a> for NumStr {
    fn from_sql(
        _: &tokio_postgres::types::Type,
        raw: &'a [u8],
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        fn u16_at(raw: &[u8], off: usize) -> Option<u16> {
            Some(u16::from_be_bytes(raw.get(off..off + 2)?.try_into().ok()?))
        }
        // Заголовок: ndigits, weight, sign, dscale; NaN — без разрядов.
        let ndigits = u16_at(raw, 0).ok_or("numeric: короткий заголовок")? as usize;
        let weight = i16::from_be_bytes(raw.get(2..4).ok_or("numeric: вес")?.try_into()?);
        let sign = u16_at(raw, 4).ok_or("numeric: знак")?;
        let dscale = u16_at(raw, 6).ok_or("numeric: dscale")?;
        if sign == 0xC000 {
            return Ok(NumStr("NaN".into()));
        }
        let mut digits = Vec::with_capacity(ndigits);
        for i in 0..ndigits {
            digits.push(u16_at(raw, 8 + i * 2).ok_or("numeric: разряд")?);
        }
        if sign != 0x0000 && sign != 0x4000 {
            return Err(format!("numeric: неизвестный знак {sign:#06x}").into());
        }

        // Целая часть: разряды 0..=weight (каждый — 4 цифры с ведущими
        // нулями, кроме самого старшего).
        let mut out = String::new();
        if sign == 0x4000 {
            out.push('-');
        }
        let int_groups = weight + 1;
        if int_groups <= 0 {
            out.push('0');
        } else {
            for i in 0..int_groups as usize {
                let d = digits.get(i).copied().unwrap_or(0);
                if i == 0 {
                    out.push_str(&d.to_string());
                } else {
                    out.push_str(&format!("{d:04}"));
                }
            }
        }
        // Дробная часть: dscale цифр из групп после точки.
        if dscale > 0 {
            out.push('.');
            let start = int_groups.max(0) as usize;
            let mut frac = String::new();
            for d in digits.iter().skip(start) {
                frac.push_str(&format!("{d:04}"));
            }
            out.push_str(&frac.chars().take(dscale as usize).collect::<String>());
            while out.len() - out.rfind('.').map(|p| p + 1).unwrap_or(0) < dscale as usize {
                out.push('0');
            }
        }
        Ok(NumStr(out))
    }

    fn accepts(ty: &tokio_postgres::types::Type) -> bool {
        *ty == tokio_postgres::types::Type::NUMERIC
    }
}

/// Строка результата: значения по индексу (потребители читают
/// row[0]/row[1] — имена колонок не нужны).
pub type QueryResult = Vec<Vec<CellValue>>;

/// Результат с именами колонок (db_viewer, кусок 7). Колонки берутся
/// из prepare-метаданных — известны даже при нуле строк. affected:
/// для SELECT — число строк (паритет cur.rowcount psycopg2), для
/// записей — число затронутых строк.
#[derive(Debug)]
pub struct QueryFull {
    pub columns: Vec<String>,
    pub rows: QueryResult,
    pub affected: u64,
}

/// Параметры запроса: строки с явными кастами в SQL
/// (`($1::text)::int8` — состав Python-сторона из метаданных
/// таблицы); None → NULL. Текстовый параметр совместим с любой
/// колонкой после каста.
pub type SqlParams = [Option<String>];

/// Конверсия ячейки по типу колонки; NULL→None обязан дойти как Null.
pub fn cell_value(row: &Row, index: usize) -> CellValue {
    let column = &row.columns()[index];
    match column.type_().name() {
        "bool" => row
            .try_get::<_, Option<bool>>(index)
            .map(|v| v.map(CellValue::Bool).unwrap_or(CellValue::Null))
            .unwrap_or(CellValue::Null),
        "int2" | "int4" | "int8" => row
            .try_get::<_, Option<i64>>(index)
            .map(|v| v.map(CellValue::Int).unwrap_or(CellValue::Null))
            .unwrap_or_else(|_| {
                // int2/int4 приходят как i32/i16 — пробуем шире.
                row.try_get::<_, Option<i32>>(index)
                    .map(|v| v.map(|n| CellValue::Int(n as i64)).unwrap_or(CellValue::Null))
                    .unwrap_or(CellValue::Null)
            }),
        "float4" | "float8" => row
            .try_get::<_, Option<f64>>(index)
            .map(|v| v.map(CellValue::Float).unwrap_or(CellValue::Null))
            .unwrap_or(CellValue::Null),
        "text" | "varchar" | "name" | "citext" => row
            .try_get::<_, Option<String>>(index)
            .map(|v| v.map(CellValue::Text).unwrap_or(CellValue::Null))
            .unwrap_or(CellValue::Null),
        "json" | "jsonb" => row
            .try_get::<_, Option<serde_json::Value>>(index)
            .map(|v| {
                v.map(|json| CellValue::Text(json.to_string()))
                    .unwrap_or(CellValue::Null)
            })
            .unwrap_or(CellValue::Null),
        "bytea" => row
            .try_get::<_, Option<Vec<u8>>>(index)
            .map(|v| v.map(CellValue::Bytes).unwrap_or(CellValue::Null))
            .unwrap_or(CellValue::Null),
        "timestamp" | "timestamptz" | "date" | "time" => row
            .try_get::<_, Option<chrono::NaiveDateTime>>(index)
            .map(|v| {
                v.map(|dt| CellValue::Text(dt.format("%Y-%m-%d %H:%M:%S%.f").to_string()))
                    .unwrap_or(CellValue::Null)
            })
            .unwrap_or_else(|_| {
                // timestamptz — Offset/DateTime с зоной; отдаём ISO-строку.
                row.try_get::<_, Option<chrono::DateTime<chrono::Utc>>>(index)
                    .map(|v| {
                        v.map(|dt| CellValue::Text(dt.to_rfc3339()))
                            .unwrap_or(CellValue::Null)
                    })
                    .unwrap_or(CellValue::Null)
            }),
        // numeric — бинарный декодер (base-10000 digits, weight/sign/
        // dscale): паритет str(Decimal) psycopg2. uuid — канонический
        // hex. Остальная экзотика — заглушка: запрос не валится
        // (полный generic-маппинг — срез 4б, кандидат: simple_query).
        "numeric" => row
            .try_get::<_, Option<NumStr>>(index)
            .map(|v| v.map(|n| CellValue::Text(n.0)).unwrap_or(CellValue::Null))
            .unwrap_or(CellValue::Null),
        "uuid" => row
            .try_get::<_, Option<uuid::Uuid>>(index)
            .map(|v| v.map(|u| CellValue::Text(u.to_string())).unwrap_or(CellValue::Null))
            .unwrap_or(CellValue::Null),
        _ => {
            struct NullProbe;
            impl<'a> tokio_postgres::types::FromSql<'a> for NullProbe {
                fn from_sql(
                    _: &tokio_postgres::types::Type,
                    _: &'a [u8],
                ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
                    Ok(NullProbe)
                }
                fn from_sql_null(
                    _: &tokio_postgres::types::Type,
                ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
                    Ok(NullProbe)
                }
                fn accepts(_: &tokio_postgres::types::Type) -> bool {
                    true
                }
            }
            match row.try_get::<_, Option<NullProbe>>(index) {
                Ok(Some(_)) => CellValue::Text(format!(
                    "<{}:{}>",
                    column.type_().name(),
                    column.name()
                )),
                _ => CellValue::Null,
            }
        }
    }
}

pub struct DbSession {
    host: String,
    port: u16,
    login: String,
    database: String,
    client: Mutex<Option<Arc<Client>>>,
    connect_timeout: Duration,
    query_timeout: Duration,
    successful_password: Mutex<Option<Zeroizing<String>>>,
}

impl DbSession {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        host: impl Into<String>,
        port: u16,
        login: impl Into<String>,
        database: impl Into<String>,
        connect_timeout: Duration,
        query_timeout: Duration,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            login: login.into(),
            database: database.into(),
            client: Mutex::new(None),
            connect_timeout,
            query_timeout,
            successful_password: Mutex::new(None),
        }
    }

    /// Честный статус: сокет умер асинхронно (connection-таск) —
    /// is_closed становится true без наших вызовов (паритет
    /// asyncpg.is_closed).
    pub fn is_connected(&self) -> bool {
        self.client
            .lock()
            .map(|guard| guard.as_ref().is_some_and(|client| !client.is_closed()))
            .unwrap_or(false)
    }

    pub fn successful_password(&self) -> Option<String> {
        self.successful_password
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|s| s.as_str().to_string()))
    }

    /// Подключение с перебором паролей. 28P01 — следующая попытка,
    /// любой другой код — немедленный отказ (паритет db.py/workers.py).
    /// Пароли принимает аргументом (фасад тянет их из PasswordManager).
    pub async fn connect(&self, passwords: &[String]) -> Result<String, DbError> {
        if self.is_connected() {
            return Ok(self.successful_password().unwrap_or_default());
        }

        let mut attempts = 0;
        let mut last_error = String::new();
        for password in passwords {
            attempts += 1;
            let mut config = tokio_postgres::Config::new();
            config.host(&self.host);
            config.port(self.port);
            config.user(&self.login);
            config.dbname(&self.database);
            config.password(password.as_str());
            config.application_name("CashControl");

            let attempt =
                tokio::time::timeout(self.connect_timeout, config.connect(NoTls));
            let (client, connection) = match attempt.await {
                Ok(Ok(pair)) => pair,
                Ok(Err(err)) => {
                    if err
                        .code()
                        .is_some_and(|code| code.code() == SQLSTATE_INVALID_PASSWORD)
                    {
                        last_error = describe(&err);
                        continue;
                    }
                    return Err(DbError::Server(describe(&err)));
                }
                Err(_elapsed) => {
                    return Err(DbError::ConnectTimeout {
                        host: self.host.clone(),
                        port: self.port,
                        database: self.database.clone(),
                    })
                }
            };

            // Future соединения привязано к рантайму: хранится спавном.
            // JoinHandle бросается — соединение живёт само; разрыв
            // сокета заметен через Client::is_closed().
            tokio::spawn(connection);
            let password = password.as_str().to_string();
            *self.successful_password.lock().unwrap() = Some(Zeroizing::new(password.clone()));
            *self.client.lock().unwrap() = Some(Arc::new(client));
            return Ok(password);
        }
        Err(DbError::AuthFailed {
            attempts,
            reason: last_error,
        })
    }

    /// Запрос с таймаутом и CancelRequest на срыве дедлайна: запрос
    /// гасится на сервере, соединение живёт (паритет CancelRequest
    /// asyncpg; прототип дропал future — запрос продолжался).
    /// Точность отмены — один запрос в полёте: сериализует фасад.
    pub async fn query(&self, sql: &str) -> Result<QueryResult, DbError> {
        let client = self
            .client
            .lock()
            .map_err(|_| DbError::Closed("состояние сессии повреждено".into()))?
            .clone()
            .ok_or_else(|| DbError::Closed("нет соединения".into()))?;
        let cancel_token = client.cancel_token();
        let run = client.query(sql, &[]);

        let rows: Vec<Row> = match tokio::time::timeout(self.query_timeout, run).await
        {
            Ok(Ok(rows)) => rows,
            Ok(Err(err)) => {
                return Err(if err.is_closed() {
                    DbError::Closed(describe(&err))
                } else {
                    DbError::Server(describe(&err))
                })
            }
            Err(_elapsed) => {
                // Лучший запрос на отмену: второе TCP-соединение с
                // CancelRequest; на idle/мёртвом сервер молчит — безопасно.
                let _ = cancel_token.cancel_query(NoTls).await;
                return Err(DbError::QueryTimeout);
            }
        };

        Ok(rows
            .iter()
            .map(|row| {
                (0..row.columns().len())
                    .map(|index| cell_value(row, index))
                    .collect()
            })
            .collect())
    }

    /// Запрос с именами колонок и параметрами (db_viewer, кусок 7).
    /// Таймаут/CancelRequest — паритет query; prepare даёт колонки
    /// даже при нуле строк.
    pub async fn query_full(
        &self,
        sql: &str,
        params: &SqlParams,
    ) -> Result<QueryFull, DbError> {
        let client = self
            .client
            .lock()
            .map_err(|_| DbError::Closed("состояние сессии повреждено".into()))?
            .clone()
            .ok_or_else(|| DbError::Closed("нет соединения".into()))?;
        let cancel_token = client.cancel_token();
        let bound: Vec<Option<&str>> = params.iter().map(|p| p.as_deref()).collect();
        let bound_ref: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
            bound.iter().map(|p| p as &(dyn tokio_postgres::types::ToSql + Sync)).collect();

        let statement = match tokio::time::timeout(self.connect_timeout, client.prepare(sql)).await
        {
            Ok(Ok(stmt)) => stmt,
            Ok(Err(err)) => {
                return Err(if err.is_closed() {
                    DbError::Closed(describe(&err))
                } else {
                    DbError::Server(describe(&err))
                })
            }
            Err(_elapsed) => {
                let _ = cancel_token.cancel_query(NoTls).await;
                return Err(DbError::QueryTimeout);
            }
        };

        let columns: Vec<String> = statement
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect();

        // Диспетчеризация по prepare-метаданным: пустые колонки —
        // запись (execute даёт affected), иначе чтение (query даёт
        // строки; affected = число строк — паритет cur.rowcount).
        if columns.is_empty() {
            let run = client.execute(&statement, &bound_ref);
            let affected = match tokio::time::timeout(self.query_timeout, run).await {
                Ok(Ok(n)) => n,
                Ok(Err(err)) => {
                    return Err(if err.is_closed() {
                        DbError::Closed(describe(&err))
                    } else {
                        DbError::Server(describe(&err))
                    })
                }
                Err(_elapsed) => {
                    let _ = cancel_token.cancel_query(NoTls).await;
                    return Err(DbError::QueryTimeout);
                }
            };
            return Ok(QueryFull {
                columns,
                rows: Vec::new(),
                affected,
            });
        }

        let run = client.query(&statement, &bound_ref);
        let rows: Vec<Row> = match tokio::time::timeout(self.query_timeout, run).await {
            Ok(Ok(rows)) => rows,
            Ok(Err(err)) => {
                return Err(if err.is_closed() {
                    DbError::Closed(describe(&err))
                } else {
                    DbError::Server(describe(&err))
                })
            }
            Err(_elapsed) => {
                let _ = cancel_token.cancel_query(NoTls).await;
                return Err(DbError::QueryTimeout);
            }
        };

        let affected = rows.len() as u64;
        Ok(QueryFull {
            columns,
            rows: rows
                .iter()
                .map(|row| {
                    (0..row.columns().len())
                        .map(|index| cell_value(row, index))
                        .collect()
                })
                .collect(),
            affected,
        })
    }

    /// Параметризованная запись (UPDATE/DELETE/INSERT), rows affected.
    /// Таймаут/CancelRequest — паритет query; автокоммит.
    pub async fn execute_params(
        &self,
        sql: &str,
        params: &SqlParams,
    ) -> Result<u64, DbError> {
        let client = self
            .client
            .lock()
            .map_err(|_| DbError::Closed("состояние сессии повреждено".into()))?
            .clone()
            .ok_or_else(|| DbError::Closed("нет соединения".into()))?;
        let cancel_token = client.cancel_token();
        let bound: Vec<Option<&str>> = params.iter().map(|p| p.as_deref()).collect();
        let bound_ref: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
            bound.iter().map(|p| p as &(dyn tokio_postgres::types::ToSql + Sync)).collect();

        let statement = match tokio::time::timeout(self.connect_timeout, client.prepare(sql)).await
        {
            Ok(Ok(stmt)) => stmt,
            Ok(Err(err)) => {
                return Err(if err.is_closed() {
                    DbError::Closed(describe(&err))
                } else {
                    DbError::Server(describe(&err))
                })
            }
            Err(_elapsed) => {
                let _ = cancel_token.cancel_query(NoTls).await;
                return Err(DbError::QueryTimeout);
            }
        };

        let run = client.execute(&statement, &bound_ref);
        match tokio::time::timeout(self.query_timeout, run).await {
            Ok(Ok(n)) => Ok(n),
            Ok(Err(err)) => Err(if err.is_closed() {
                DbError::Closed(describe(&err))
            } else {
                DbError::Server(describe(&err))
            }),
            Err(_elapsed) => {
                let _ = cancel_token.cancel_query(NoTls).await;
                Err(DbError::QueryTimeout)
            }
        }
    }

    /// Multi-statement скрипт (BEGIN; ...; COMMIT;) без параметров:
    /// simple protocol. Отмена на дедлайне оставляет транзакцию
    /// открытой — вызывающий закрывает соединение (воркер viewer'а
    /// закрывает всегда).
    pub async fn batch_execute(&self, sql: &str) -> Result<(), DbError> {
        let client = self
            .client
            .lock()
            .map_err(|_| DbError::Closed("состояние сессии повреждено".into()))?
            .clone()
            .ok_or_else(|| DbError::Closed("нет соединения".into()))?;
        let cancel_token = client.cancel_token();

        match tokio::time::timeout(self.query_timeout, client.batch_execute(sql)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(if err.is_closed() {
                DbError::Closed(describe(&err))
            } else {
                DbError::Server(describe(&err))
            }),
            Err(_elapsed) => {
                let _ = cancel_token.cancel_query(NoTls).await;
                Err(DbError::QueryTimeout)
            }
        }
    }

    /// Ручная отмена текущего запроса (worker.cancel() viewer'а):
    /// CancelRequest вторым соединением, best-effort. На idle сервер
    /// молчит и закрывает cancel-соединение — безопасно.
    pub async fn cancel_running(&self) -> Result<(), DbError> {
        let client = self
            .client
            .lock()
            .map_err(|_| DbError::Closed("состояние сессии повреждено".into()))?
            .clone()
            .ok_or_else(|| DbError::Closed("нет соединения".into()))?;
        let token = client.cancel_token();
        match tokio::time::timeout(Duration::from_secs(5), token.cancel_query(NoTls)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(DbError::Server(describe(&err))),
            Err(_elapsed) => Err(DbError::Server("cancel не завершился".into())),
        }
    }

    /// Мягкое закрытие: дроп Arc клиента (connection-таск завершается).
    pub async fn disconnect(&self) {
        if let Ok(mut guard) = self.client.lock() {
            guard.take();
        }
        if let Ok(mut guard) = self.successful_password.lock() {
            guard.take();
        }
    }
}

#[cfg(test)]
mod integration {
    //! Приёмка на живом сервере (только чтение): CC4_DB_HOST,
    //! CC4_DB_USER, CC4_DB_PASS, CC4_DB_NAME (дефолт cards).

    use super::*;
    use std::time::Duration;

    /// Пароли из файла (stdout питона замусорен строкой логгера —
    /// берём последние строки файла; по одному паролю на строку).
    fn db_passwords() -> Option<Vec<String>> {
        let path = std::env::var("CC4_DB_PASS_FILE").ok()?;
        let raw = std::fs::read_to_string(path).ok()?;
        let passwords: Vec<String> = raw
            .lines()
            .filter(|l| !l.starts_with('[') && !l.is_empty() && !l.contains("| INFO") && !l.contains("Logger"))
            .map(str::to_string)
            .collect();
        (!passwords.is_empty()).then_some(passwords)
    }

    fn env_session(query_timeout: Duration) -> Option<DbSession> {
        let Ok(host) = std::env::var("CC4_DB_HOST") else {
            eprintln!("пропущено: CC4_DB_HOST не задан");
            return None;
        };
        let user = std::env::var("CC4_DB_USER").unwrap_or_else(|_| "postgres".into());
        let database = std::env::var("CC4_DB_NAME").unwrap_or_else(|_| "cards".into());
        Some(DbSession::new(
            host, 5432, user, database,
            Duration::from_secs(10), query_timeout,
        ))
    }

    #[tokio::test]
    async fn connect_query_parallel_password_iteration() {
        let Some(passwords) = db_passwords() else {
            eprintln!("пропущено: CC4_DB_PASS_FILE не задан");
            return;
        };
        let expected = passwords[0].clone();
        let Some(session) = env_session(Duration::from_secs(10)) else {
            return;
        };
        let password = session.connect(&passwords).await.expect("connect");
        assert_eq!(password, expected);
        assert!(session.is_connected());
        assert_eq!(session.successful_password().as_deref(), Some(expected.as_str()));

        let rows = session.query("SELECT version()").await.expect("version");
        assert!(matches!(&rows[0][0], CellValue::Text(t) if t.contains("PostgreSQL")));

        // Параллельные запросы на одном соединении (pipelining).
        let shared = Arc::new(session);
        let mut tasks = Vec::new();
        for i in 0..8i64 {
            let session = shared.clone();
            tasks.push(tokio::spawn(async move {
                let rows = session
                    .query(&format!("SELECT {i}"))
                    .await
                    .expect("parallel query");
                assert_eq!(rows[0][0], CellValue::Int(i));
            }));
        }
        for task in tasks {
            tokio::join! { async { task.await.expect("join"); } };
        }
        shared.disconnect().await;
    }

    #[tokio::test]
    async fn wrong_first_password_falls_through() {
        let Some(mut passwords) = db_passwords() else { return; };
        passwords.insert(0, "неверный-пароль".into());
        let Some(session) = env_session(Duration::from_secs(10)) else {
            return;
        };
        session.connect(&passwords).await.expect("перебор паролей");
        assert!(session.is_connected());
        session.disconnect().await;
    }

    #[tokio::test]
    async fn query_timeout_cancels_but_connection_survives() {
        let Some(passwords) = db_passwords() else { return; };
        let Some(session) = env_session(Duration::from_millis(800)) else {
            return;
        };
        session.connect(&passwords).await.expect("connect");
        // pg_sleep 5с против дедлайна 0.8с: cancel_token гасит запрос,
        // соединение остаётся живым (ключевое отличие от дропа future).
        let err = session.query("SELECT pg_sleep(5)").await.unwrap_err();
        assert!(matches!(err, DbError::QueryTimeout), "ошибка: {err}");
        assert!(session.is_connected(), "соединение убито после таймаута");
        let rows = session.query("SELECT 42").await.expect("жив после cancel");
        assert_eq!(rows[0][0], CellValue::Int(42));
        session.disconnect().await;
    }

    #[tokio::test]
    async fn query_full_returns_columns_and_rows() {
        let Some(passwords) = db_passwords() else { return; };
        let Some(session) = env_session(Duration::from_secs(10)) else {
            return;
        };
        session.connect(&passwords).await.expect("connect");

        // Колонки известны даже при нуле строк (prepare-метаданные).
        let full = session
            .query_full("SELECT 1::int8 AS a, 'текст'::text AS b, NULL::text AS c", &[])
            .await
            .expect("query_full");
        assert_eq!(full.columns, ["a", "b", "c"]);
        assert_eq!(full.rows[0][0], CellValue::Int(1));
        assert_eq!(full.rows[0][1], CellValue::Text("текст".into()));
        assert_eq!(full.rows[0][2], CellValue::Null);
        assert_eq!(full.affected, 1, "для SELECT affected = число строк");

        // Ноль строк: колонки есть, строк нет.
        let empty = session
            .query_full("SELECT 1::int8 AS x WHERE false", &[])
            .await
            .expect("empty");
        assert_eq!(empty.columns, ["x"]);
        assert!(empty.rows.is_empty());
        assert_eq!(empty.affected, 0);

        // Запись: колонок нет, affected = число затронутых строк.
        session
            .batch_execute("CREATE TEMP TABLE cc4_probe_run (n int8)")
            .await
            .expect("temp table");
        let write = session
            .query_full(
                "INSERT INTO cc4_probe_run (n) SELECT generate_series(1, 3)",
                &[],
            )
            .await
            .expect("insert via query_full");
        assert!(write.columns.is_empty(), "INSERT без RETURNING: колонок нет");
        assert!(write.rows.is_empty());
        assert_eq!(write.affected, 3, "INSERT: affected = строк затронуто");

        session.disconnect().await;
    }

    #[tokio::test]
    async fn numeric_and_uuid_decode_to_text() {
        let Some(passwords) = db_passwords() else { return; };
        let Some(session) = env_session(Duration::from_secs(10)) else {
            return;
        };
        session.connect(&passwords).await.expect("connect");
        let full = session
            .query_full(
                "SELECT 1234.5670::numeric AS num, \
                 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid AS uid",
                &[],
            )
            .await
            .expect("numeric/uuid");
        assert_eq!(full.rows[0][0], CellValue::Text("1234.5670".into()));
        assert_eq!(
            full.rows[0][1],
            CellValue::Text("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11".into())
        );
        // NULL numeric — Null (не заглушка).
        let full = session
            .query_full("SELECT NULL::numeric AS n", &[])
            .await
            .expect("null numeric");
        assert_eq!(full.rows[0][0], CellValue::Null);
        session.disconnect().await;
    }

    #[tokio::test]
    async fn execute_params_roundtrip_with_text_casts() {
        let Some(passwords) = db_passwords() else { return; };
        let Some(session) = env_session(Duration::from_secs(10)) else {
            return;
        };
        session.connect(&passwords).await.expect("connect");

        // TEMP-таблица живёт до конца сессии — за собой убирает disconnect.
        session
            .batch_execute("CREATE TEMP TABLE cc4_probe_params (n int8, s text, d numeric)")
            .await
            .expect("temp table");

        // Касты ($n::text)::type — строковые параметры проходят против
        // любой колонки; NULL доходит как NULL.
        let affected = session
            .execute_params(
                "INSERT INTO cc4_probe_params (n, s, d) \
                 VALUES (($1::text)::int8, ($2::text)::text, ($3::text)::numeric)",
                &[Some("42".into()), Some("значение".into()), None],
            )
            .await
            .expect("insert");
        assert_eq!(affected, 1);

        let full = session
            .query_full("SELECT n, s, d FROM cc4_probe_params", &[])
            .await
            .expect("select");
        assert_eq!(full.columns, ["n", "s", "d"]);
        assert_eq!(full.rows[0][0], CellValue::Int(42));
        assert_eq!(full.rows[0][1], CellValue::Text("значение".into()));
        assert_eq!(full.rows[0][2], CellValue::Null);

        // UPDATE с параметром-условием.
        let affected = session
            .execute_params(
                "UPDATE cc4_probe_params SET s = ($1::text)::text WHERE n = ($2::text)::int8",
                &[Some("правка".into()), Some("42".into())],
            )
            .await
            .expect("update");
        assert_eq!(affected, 1);

        session.disconnect().await;
    }

    #[tokio::test]
    async fn cancel_running_kills_long_query_connection_survives() {
        let Some(passwords) = db_passwords() else { return; };
        let Some(session) = env_session(Duration::from_secs(30)) else {
            return;
        };
        session.connect(&passwords).await.expect("connect");

        let worker = std::sync::Arc::new(session);
        let task_worker = worker.clone();
        let task = tokio::spawn(async move { task_worker.query("SELECT pg_sleep(10)").await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        worker.cancel_running().await.expect("cancel");
        let result = task.await.expect("join").expect_err("query отменён");
        assert!(
            matches!(result, DbError::Server(_)),
            "ожидалась серверная отмена: {result}"
        );
        assert!(worker.is_connected(), "соединение убито после cancel");
        let rows = worker.query("SELECT 7").await.expect("жив после cancel");
        assert_eq!(rows[0][0], CellValue::Int(7));
        worker.disconnect().await;
    }
}
