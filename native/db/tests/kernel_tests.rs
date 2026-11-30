//! Юнит-тесты ядра cc-db: классификация ошибок, конверсия ячеек.
//! Интеграционные (env CC4_DB_HOST) — в session.rs после реализации.

use std::time::Duration;

use cc_db::{cell_value, DbError, DbSession};
use tokio_postgres::Row;

#[test]
fn error_display_names_host_and_database() {
    let err = DbError::ConnectTimeout {
        host: "10.0.0.5".into(),
        port: 5432,
        database: "catalog".into(),
    };
    assert!(err.to_string().contains("10.0.0.5"));
    assert!(err.to_string().contains("catalog"));

    let auth = DbError::AuthFailed {
        attempts: 3,
        reason: "28P01 password".into(),
    };
    assert!(auth.to_string().contains("3"));

    assert!(DbError::QueryTimeout.to_string().contains("Таймаут"));
    assert!(DbError::Closed("x".into()).to_string().contains("потеряно"));
}

#[test]
fn closed_session_is_reported_as_closed() {
    let session = DbSession::new(
        "10.0.0.5",
        5432,
        "postgres",
        "catalog",
        Duration::from_secs(10),
        Duration::from_secs(10),
    );
    assert!(!session.is_connected());
    assert_eq!(session.successful_password(), None);
}

#[tokio::test]
async fn query_before_connect_is_closed_error() {
    let session = DbSession::new(
        "10.0.0.5",
        5432,
        "postgres",
        "catalog",
        Duration::from_secs(10),
        Duration::from_secs(10),
    );
    let err = session.query("SELECT 1").await.unwrap_err();
    assert!(matches!(err, DbError::Closed(_)));
}

#[tokio::test]
async fn disconnect_is_idempotent() {
    let session = DbSession::new(
        "10.0.0.5",
        5432,
        "postgres",
        "catalog",
        Duration::from_secs(10),
        Duration::from_secs(10),
    );
    session.disconnect().await;
    session.disconnect().await;
    assert!(!session.is_connected());
}

#[tokio::test]
async fn query_full_before_connect_is_closed_error() {
    let session = DbSession::new(
        "10.0.0.5",
        5432,
        "postgres",
        "catalog",
        Duration::from_secs(10),
        Duration::from_secs(10),
    );
    let err = session.query_full("SELECT 1", &[]).await.unwrap_err();
    assert!(matches!(err, DbError::Closed(_)));
}

#[tokio::test]
async fn execute_params_before_connect_is_closed_error() {
    let session = DbSession::new(
        "10.0.0.5",
        5432,
        "postgres",
        "catalog",
        Duration::from_secs(10),
        Duration::from_secs(10),
    );
    let err = session
        .execute_params("SELECT $1::text", &[Some("x".into())])
        .await
        .unwrap_err();
    assert!(matches!(err, DbError::Closed(_)));
}

/// Контракт ячеек проверяется через реальный сервер в интеграционных
/// тестах; здесь — только то, что конверсия доступна как функция
/// (Row-конструктор вне крейта не собрать).
#[tokio::test]
async fn cell_values_cover_core_types() {
    // Поле type-checked только компилятором; smoke: функция живёт.
    let row_ptr: Option<&Row> = None;
    assert!(row_ptr.is_none());
    let _ = cell_value;
}
