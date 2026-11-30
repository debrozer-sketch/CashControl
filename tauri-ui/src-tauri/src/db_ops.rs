use std::path::Path;
use std::time::{Duration, Instant};

use cc_db::{CellValue, DbSession};
use serde::Serialize;

#[derive(Serialize)]
pub struct DbTableDto {
    pub schema: String,
    pub name: String,
}

#[derive(Serialize)]
pub struct DbQueryResponse {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub affected: u64,
    pub elapsed_ms: u128,
}

pub(crate) fn format_cell(c: &CellValue) -> Option<String> {
    match c {
        CellValue::Null => None,
        CellValue::Bool(b) => Some(b.to_string()),
        CellValue::Int(i) => Some(i.to_string()),
        CellValue::Float(f) => Some(f.to_string()),
        CellValue::Decimal(d) => Some(d.clone()),
        CellValue::Text(s) => Some(s.clone()),
        CellValue::Bytes(b) => Some(format!("<{} bytes>", b.len())),
        CellValue::Json(v) => Some(v.to_string()),
        CellValue::Date(d) => Some(d.to_string()),
        CellValue::Time(t) => Some(t.to_string()),
        CellValue::Timestamp(ts) => Some(ts.format("%Y-%m-%d %H:%M:%S").to_string()),
    }
}

pub(crate) async fn open_db(ip: &str, database: &str, data_dir: &Path) -> Result<DbSession, String> {
    let (login, port, passwords) = crate::cash_ops::load_db_cfg(data_dir);
    let session = DbSession::new(
        ip,
        port,
        login,
        database,
        Duration::from_secs(5),
        Duration::from_secs(15),
    );
    session
        .connect(&passwords)
        .await
        .map_err(|e| format!("PostgreSQL ({database}): {e}"))?;
    Ok(session)
}

pub async fn list_databases(ip: &str, data_dir: &Path) -> Result<Vec<String>, String> {
    let session = match open_db(ip, "catalog", data_dir).await {
        Ok(s) => s,
        Err(_) => open_db(ip, "postgres", data_dir).await?,
    };
    let res = session
        .query_full(
            "SELECT datname FROM pg_database WHERE datistemplate = false ORDER BY datname",
            &[],
        )
        .await
        .map_err(|e| format!("Список баз: {e}"))?;
    let mut out = Vec::new();
    for row in res.rows {
        if let Some(Some(name)) = row.first().map(format_cell) {
            out.push(name);
        }
    }
    Ok(out)
}

pub async fn list_tables(ip: &str, database: &str, data_dir: &Path) -> Result<Vec<DbTableDto>, String> {
    let session = open_db(ip, database, data_dir).await?;
    let res = session
        .query_full(
            "SELECT schemaname, tablename FROM pg_tables WHERE schemaname NOT IN ('pg_catalog', 'information_schema') ORDER BY schemaname, tablename",
            &[],
        )
        .await
        .map_err(|e| format!("Список таблиц: {e}"))?;
    let mut out = Vec::new();
    for row in res.rows {
        let schema = row.first().and_then(format_cell).unwrap_or_else(|| "public".into());
        let name = row.get(1).and_then(format_cell).unwrap_or_default();
        if !name.is_empty() {
            out.push(DbTableDto { schema, name });
        }
    }
    Ok(out)
}

pub async fn run_query(
    ip: &str,
    database: &str,
    sql: &str,
    data_dir: &Path,
) -> Result<DbQueryResponse, String> {
    let started = Instant::now();
    let session = open_db(ip, database, data_dir).await?;
    let res = session
        .query_full(sql, &[])
        .await
        .map_err(|e| format!("SQL: {e}"))?;
    let rows = res
        .rows
        .iter()
        .map(|r| r.iter().map(format_cell).collect())
        .collect();
    Ok(DbQueryResponse {
        columns: res.columns,
        rows,
        affected: res.affected,
        elapsed_ms: started.elapsed().as_millis(),
    })
}


fn is_safe_ident(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub async fn update_cell(
    ip: &str,
    database: &str,
    schema: &str,
    table: &str,
    column: &str,
    new_value: Option<String>,
    pk_column: &str,
    pk_value: String,
    data_dir: &Path,
) -> Result<u64, String> {
    if !is_safe_ident(schema) || !is_safe_ident(table) || !is_safe_ident(column) || !is_safe_ident(pk_column) {
        return Err("Недопустимое имя таблицы или колонки".into());
    }
    let session = open_db(ip, database, data_dir).await?;
    let sql = format!(
        "UPDATE \"{schema}\".\"{table}\" SET \"{column}\" = $1::text WHERE \"{pk_column}\"::text = $2::text"
    );
    let params = [new_value, Some(pk_value)];
    let res = session
        .query_full(&sql, &params)
        .await
        .map_err(|e| format!("Ошибка обновления: {e}"))?;
    Ok(res.affected)
}


pub async fn delete_rows(
    ip: &str,
    database: &str,
    schema: &str,
    table: &str,
    pk_column: &str,
    pk_values: Vec<String>,
    data_dir: &Path,
) -> Result<u64, String> {
    if !is_safe_ident(schema) || !is_safe_ident(table) || !is_safe_ident(pk_column) {
        return Err("Недопустимое имя таблицы или колонки".into());
    }
    if pk_values.is_empty() {
        return Ok(0);
    }
    let session = open_db(ip, database, data_dir).await?;
    let sql = format!(
        "DELETE FROM \"{schema}\".\"{table}\" WHERE \"{pk_column}\"::text = $1::text"
    );
    let mut total = 0u64;
    for val in pk_values {
        let params = [Some(val)];
        let res = session
            .query_full(&sql, &params)
            .await
            .map_err(|e| format!("Ошибка удаления: {e}"))?;
        total += res.affected;
    }
    Ok(total)
}
