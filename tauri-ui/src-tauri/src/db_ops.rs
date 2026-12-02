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

pub async fn insert_row(
    ip: &str,
    database: &str,
    schema: &str,
    table: &str,
    columns: Vec<String>,
    values: Vec<Option<String>>,
    data_dir: &Path,
) -> Result<u64, String> {
    if !is_safe_ident(schema) || !is_safe_ident(table) {
        return Err("Недопустимое имя таблицы".into());
    }
    if columns.len() != values.len() {
        return Err("Несовпадение числа колонок и значений".into());
    }
    for col in &columns {
        if !is_safe_ident(col) {
            return Err(format!("Недопустимое имя колонки: {col}"));
        }
    }

    let session = open_db(ip, database, data_dir).await?;
    if columns.is_empty() {
        let sql = format!("INSERT INTO \"{schema}\".\"{table}\" DEFAULT VALUES");
        let res = session
            .query_full(&sql, &[])
            .await
            .map_err(|e| format!("Ошибка вставки: {e}"))?;
        return Ok(res.affected);
    }

    // Типы колонок из pg_attribute — для корректного приведения $i::type.
    let type_params = [Some(schema.to_string()), Some(table.to_string())];
    let mut type_map = std::collections::HashMap::<String, String>::new();
    if let Ok(tres) = session
        .query_full(
            "SELECT a.attname, format_type(a.atttypid, a.atttypmod) \
             FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1::text AND c.relname = $2::text AND a.attnum > 0 AND NOT a.attisdropped",
            &type_params,
        )
        .await
    {
        for r in &tres.rows {
            if let (Some(Some(cname)), Some(Some(ctype))) =
                (r.first().map(format_cell), r.get(1).map(format_cell))
            {
                type_map.insert(cname, ctype);
            }
        }
    }

    let cols_sql = columns
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let vals_sql = columns
        .iter()
        .enumerate()
        .map(|(i, c)| match type_map.get(c) {
            Some(t) if !t.is_empty() => format!("${}::{t}", i + 1),
            _ => format!("${}::text", i + 1),
        })
        .collect::<Vec<_>>()
        .join(", ");

    let sql = format!("INSERT INTO \"{schema}\".\"{table}\" ({cols_sql}) VALUES ({vals_sql})");
    let res = session
        .query_full(&sql, &values)
        .await
        .map_err(|e| format!("Ошибка вставки: {e}"))?;
    Ok(res.affected)
}
#[derive(Serialize)]
pub struct DbTableMetaDto {
    pub row_estimate: String,
    pub total_size: String,
    pub comment: String,
}

pub async fn table_meta(
    ip: &str,
    database: &str,
    schema: &str,
    table: &str,
    data_dir: &Path,
) -> Result<DbTableMetaDto, String> {
    if !is_safe_ident(schema) || !is_safe_ident(table) {
        return Err("Недопустимое имя таблицы".into());
    }
    let session = open_db(ip, database, data_dir).await?;
    let params = [Some(schema.to_string()), Some(table.to_string())];
    let res = session
        .query_full(
            "SELECT \
               GREATEST(COALESCE(s.n_live_tup, 0), COALESCE(c.reltuples::bigint, 0))::text AS row_est, \
               pg_size_pretty(pg_total_relation_size(c.oid))::text AS total_size, \
               COALESCE(obj_description(c.oid, 'pg_class'), '')::text AS comment \
             FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             LEFT JOIN pg_stat_user_tables s ON s.relid = c.oid \
             WHERE n.nspname = $1::text AND c.relname = $2::text \
             LIMIT 1",
            &params,
        )
        .await
        .map_err(|e| format!("Метаданные таблицы: {e}"))?;

    if let Some(r) = res.rows.first() {
        Ok(DbTableMetaDto {
            row_estimate: r.first().and_then(format_cell).unwrap_or_else(|| "0".into()),
            total_size: r.get(1).and_then(format_cell).unwrap_or_else(|| "—".into()),
            comment: r.get(2).and_then(format_cell).unwrap_or_default(),
        })
    } else {
        Ok(DbTableMetaDto {
            row_estimate: "0".into(),
            total_size: "—".into(),
            comment: String::new(),
        })
    }
}#[derive(Serialize)]
pub struct DbForeignKeyDto {
    pub column_name: String,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_column: String,
}

pub async fn foreign_keys(
    ip: &str,
    database: &str,
    schema: &str,
    table: &str,
    data_dir: &Path,
) -> Result<Vec<DbForeignKeyDto>, String> {
    if !is_safe_ident(schema) || !is_safe_ident(table) {
        return Err("Недопустимое имя таблицы".into());
    }
    let session = open_db(ip, database, data_dir).await?;
    let params = [Some(schema.to_string()), Some(table.to_string())];
    let res = session
        .query_full(
            "SELECT \
               a.attname::text AS column_name, \
               nf.nspname::text AS ref_schema, \
               cf.relname::text AS ref_table, \
               af.attname::text AS ref_column \
             FROM pg_constraint con \
             JOIN pg_class c ON c.oid = con.conrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = con.conkey[1] \
             JOIN pg_class cf ON cf.oid = con.confrelid \
             JOIN pg_namespace nf ON nf.oid = cf.relnamespace \
             JOIN pg_attribute af ON af.attrelid = cf.oid AND af.attnum = con.confkey[1] \
             WHERE con.contype = 'f' AND n.nspname = $1::text AND c.relname = $2::text",
            &params,
        )
        .await
        .map_err(|e| format!("Внешние ключи: {e}"))?;

    let mut out = Vec::new();
    for r in res.rows {
        let column_name = r.first().and_then(format_cell).unwrap_or_default();
        let ref_schema = r.get(1).and_then(format_cell).unwrap_or_else(|| "public".into());
        let ref_table = r.get(2).and_then(format_cell).unwrap_or_default();
        let ref_column = r.get(3).and_then(format_cell).unwrap_or_default();
        if !column_name.is_empty() && !ref_table.is_empty() && !ref_column.is_empty() {
            out.push(DbForeignKeyDto { column_name, ref_schema, ref_table, ref_column });
        }
    }
    Ok(out)
}