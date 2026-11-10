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

/// Строка результата: значения по индексу (потребители читают
/// row[0]/row[1] — имена колонок не нужны).
pub type QueryResult = Vec<Vec<CellValue>>;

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
        // numeric и прочие экзотические типы — заглушка: запрос не валится
        // (сборщикам нужны только key/value-строки; полный generic-маппинг
        // — срез 4б, кандидат: simple_query).
        _ => CellValue::Text(format!(
            "<{}:{}>",
            column.type_().name(),
            column.name()
        )),
    }
}

pub struct DbSession {
    host: String,
    port: u16,
    login: String,
    database: String,
    passwords: Vec<Zeroizing<String>>,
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
        passwords: Vec<String>,
        connect_timeout: Duration,
        query_timeout: Duration,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            login: login.into(),
            database: database.into(),
            passwords: passwords.into_iter().map(Zeroizing::new).collect(),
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
    pub async fn connect(&self) -> Result<String, DbError> {
        if self.is_connected() {
            return Ok(self.successful_password().unwrap_or_default());
        }

        let mut attempts = 0;
        let mut last_error = String::new();
        for password in &self.passwords {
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

    fn env_session(passwords: Vec<String>, query_timeout: Duration) -> Option<DbSession> {
        let Ok(host) = std::env::var("CC4_DB_HOST") else {
            eprintln!("пропущено: CC4_DB_HOST не задан");
            return None;
        };
        let user = std::env::var("CC4_DB_USER").unwrap_or_else(|_| "postgres".into());
        let database = std::env::var("CC4_DB_NAME").unwrap_or_else(|_| "cards".into());
        Some(DbSession::new(
            host, 5432, user, database, passwords,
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
        let Some(session) = env_session(passwords.clone(), Duration::from_secs(10)) else {
            return;
        };
        let password = session.connect().await.expect("connect");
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
        let Some(session) = env_session(passwords, Duration::from_secs(10)) else {
            return;
        };
        session.connect().await.expect("перебор паролей");
        assert!(session.is_connected());
        session.disconnect().await;
    }

    #[tokio::test]
    async fn query_timeout_cancels_but_connection_survives() {
        let Some(passwords) = db_passwords() else { return; };
        let Some(session) = env_session(passwords, Duration::from_millis(800)) else {
            return;
        };
        session.connect().await.expect("connect");
        // pg_sleep 5с против дедлайна 0.8с: cancel_token гасит запрос,
        // соединение остаётся живым (ключевое отличие от дропа future).
        let err = session.query("SELECT pg_sleep(5)").await.unwrap_err();
        assert!(matches!(err, DbError::QueryTimeout), "ошибка: {err}");
        assert!(session.is_connected(), "соединение убито после таймаута");
        let rows = session.query("SELECT 42").await.expect("жив после cancel");
        assert_eq!(rows[0][0], CellValue::Int(42));
        session.disconnect().await;
    }
}
