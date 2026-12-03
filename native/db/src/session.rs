
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use thiserror::Error;
use tokio_postgres::{Client, NoTls, Row};
use zeroize::Zeroizing;

use crate::decode::cell_value;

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

const SQLSTATE_INVALID_PASSWORD: &str = "28P01";

fn describe(err: &tokio_postgres::Error) -> String {
    match err.as_db_error() {
        Some(db) => format!("{} {}", db.code().code(), db.message()),
        None => err.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
        Decimal(String),
    Text(String),
    Bytes(Vec<u8>),
        Json(serde_json::Value),
    Date(NaiveDate),
    Time(NaiveTime),
            Timestamp(NaiveDateTime),
}

pub type QueryResult = Vec<Vec<CellValue>>;

#[derive(Debug)]
pub struct QueryFull {
    pub columns: Vec<String>,
    pub rows: QueryResult,
    pub affected: u64,
}

pub type SqlParams = [Option<String>];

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

            let attempt = tokio::time::timeout(self.connect_timeout, config.connect(NoTls));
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

                    pub async fn query(&self, sql: &str) -> Result<QueryResult, DbError> {
        let client = self
            .client
            .lock()
            .map_err(|_| DbError::Closed("состояние сессии повреждено".into()))?
            .clone()
            .ok_or_else(|| DbError::Closed("нет соединения".into()))?;
        let cancel_token = client.cancel_token();
        let run = client.query(sql, &[]);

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

        Ok(rows
            .iter()
            .map(|row| {
                (0..row.columns().len())
                    .map(|index| cell_value(row, index))
                    .collect()
            })
            .collect())
    }

                pub async fn query_full(&self, sql: &str, params: &SqlParams) -> Result<QueryFull, DbError> {
        let client = self
            .client
            .lock()
            .map_err(|_| DbError::Closed("состояние сессии повреждено".into()))?
            .clone()
            .ok_or_else(|| DbError::Closed("нет соединения".into()))?;
        let cancel_token = client.cancel_token();
        let bound: Vec<Option<&str>> = params.iter().map(|p| p.as_deref()).collect();
        let bound_ref: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = bound
            .iter()
            .map(|p| p as &(dyn tokio_postgres::types::ToSql + Sync))
            .collect();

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

            pub async fn execute_params(&self, sql: &str, params: &SqlParams) -> Result<u64, DbError> {
        let client = self
            .client
            .lock()
            .map_err(|_| DbError::Closed("состояние сессии повреждено".into()))?
            .clone()
            .ok_or_else(|| DbError::Closed("нет соединения".into()))?;
        let cancel_token = client.cancel_token();
        let bound: Vec<Option<&str>> = params.iter().map(|p| p.as_deref()).collect();
        let bound_ref: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = bound
            .iter()
            .map(|p| p as &(dyn tokio_postgres::types::ToSql + Sync))
            .collect();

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

    use super::*;
    use std::time::Duration;

            fn db_passwords() -> Option<Vec<String>> {
        let path = std::env::var("CC4_DB_PASS_FILE").ok()?;
        let raw = std::fs::read_to_string(path).ok()?;
        let passwords: Vec<String> = raw
            .lines()
            .filter(|l| {
                !l.starts_with('[')
                    && !l.is_empty()
                    && !l.contains("| INFO")
                    && !l.contains("Logger")
            })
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
            host,
            5432,
            user,
            database,
            Duration::from_secs(10),
            query_timeout,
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
        assert_eq!(
            session.successful_password().as_deref(),
            Some(expected.as_str())
        );

        let rows = session.query("SELECT version()").await.expect("version");
        assert!(matches!(&rows[0][0], CellValue::Text(t) if t.contains("PostgreSQL")));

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
        let Some(mut passwords) = db_passwords() else {
            return;
        };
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
        let Some(passwords) = db_passwords() else {
            return;
        };
        let Some(session) = env_session(Duration::from_millis(800)) else {
            return;
        };
        session.connect(&passwords).await.expect("connect");
                        let err = session.query("SELECT pg_sleep(5)").await.unwrap_err();
        assert!(matches!(err, DbError::QueryTimeout), "ошибка: {err}");
        assert!(session.is_connected(), "соединение убито после таймаута");
        let rows = session.query("SELECT 42").await.expect("жив после cancel");
        assert_eq!(rows[0][0], CellValue::Int(42));
        session.disconnect().await;
    }

    #[tokio::test]
    async fn query_full_returns_columns_and_rows() {
        let Some(passwords) = db_passwords() else {
            return;
        };
        let Some(session) = env_session(Duration::from_secs(10)) else {
            return;
        };
        session.connect(&passwords).await.expect("connect");

                let full = session
            .query_full(
                "SELECT 1::int8 AS a, 'текст'::text AS b, NULL::text AS c",
                &[],
            )
            .await
            .expect("query_full");
        assert_eq!(full.columns, ["a", "b", "c"]);
        assert_eq!(full.rows[0][0], CellValue::Int(1));
        assert_eq!(full.rows[0][1], CellValue::Text("текст".into()));
        assert_eq!(full.rows[0][2], CellValue::Null);
        assert_eq!(full.affected, 1, "для SELECT affected = число строк");

                let empty = session
            .query_full("SELECT 1::int8 AS x WHERE false", &[])
            .await
            .expect("empty");
        assert_eq!(empty.columns, ["x"]);
        assert!(empty.rows.is_empty());
        assert_eq!(empty.affected, 0);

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
        assert!(
            write.columns.is_empty(),
            "INSERT без RETURNING: колонок нет"
        );
        assert!(write.rows.is_empty());
        assert_eq!(write.affected, 3, "INSERT: affected = строк затронуто");

        session.disconnect().await;
    }

    #[tokio::test]
    async fn numeric_and_uuid_decode_to_text() {
        let Some(passwords) = db_passwords() else {
            return;
        };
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
                let full = session
            .query_full("SELECT NULL::numeric AS n", &[])
            .await
            .expect("null numeric");
        assert_eq!(full.rows[0][0], CellValue::Null);
        session.disconnect().await;
    }

    #[tokio::test]
    async fn execute_params_roundtrip_with_text_casts() {
        let Some(passwords) = db_passwords() else {
            return;
        };
        let Some(session) = env_session(Duration::from_secs(10)) else {
            return;
        };
        session.connect(&passwords).await.expect("connect");

                session
            .batch_execute("CREATE TEMP TABLE cc4_probe_params (n int8, s text, d numeric)")
            .await
            .expect("temp table");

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
        let Some(passwords) = db_passwords() else {
            return;
        };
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
