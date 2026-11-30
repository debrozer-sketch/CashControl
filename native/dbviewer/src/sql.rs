//! Порт sql.py: каталог запросов, билдеры WHERE, загрузка страницы,
//! экспорт, вставка CSV.

use regex::Regex;
use std::sync::OnceLock;

use crate::consts::MAX_TABLE_ROWS;
use crate::db::{Conn, DbError, DbResult};
use crate::format::{py_float, qi, qtable};
use crate::value::{CellValue, CellValueExt};

// ---------- каталог запросов (дословно из sql.py) ----------

pub const SQL_DATABASES: &str =
    "SELECT datname FROM pg_database WHERE NOT datistemplate ORDER BY 1";
pub const SQL_TABLES: &str =
    "SELECT c.relname AS name, c.relkind AS kind, c.reltuples::bigint AS est
    FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
    WHERE n.nspname=($1::text)::name AND c.relkind IN ('r','p','v','m') ORDER BY c.relname";
pub const SQL_COLUMNS: &str =
    "SELECT a.attname AS name, format_type(a.atttypid,a.atttypmod) AS type,
    NOT a.attnotnull AS nullable, COALESCE(pg_get_expr(ad.adbin,ad.adrelid),'') AS default_value,
    COALESCE(col_description(a.attrelid,a.attnum),'') AS comment
    FROM pg_attribute a LEFT JOIN pg_attrdef ad ON a.attrelid=ad.adrelid AND a.attnum=ad.adnum
    WHERE a.attrelid=($1::text)::regclass AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum";
pub const SQL_PK: &str = "SELECT a.attname FROM pg_index i
    JOIN pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=ANY(i.indkey)
    WHERE i.indrelid=($1::text)::regclass AND i.indisprimary
    ORDER BY array_position(i.indkey,a.attnum)";
pub const SQL_ESTIMATED: &str = "SELECT reltuples::bigint FROM pg_class c
    JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=($1::text)::name AND c.relname=($2::text)::name";
pub const SQL_COMPLETION: &str = "SELECT n.nspname,c.relname,a.attname FROM pg_class c
    JOIN pg_namespace n ON n.oid=c.relnamespace
    JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
    WHERE n.nspname NOT IN ('pg_catalog','information_schema')
      AND c.relkind IN ('r','p','v','m') ORDER BY 1,2,a.attnum";
/// Свойства таблицы для блока «О таблице» (tables_panel._load_info).
pub const SQL_TABLE_INFO: &str = "SELECT c.reltuples::bigint,\
 pg_size_pretty(pg_total_relation_size(c.oid)), \
 COALESCE(obj_description(c.oid, 'pg_class'), '') \
 FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace \
 WHERE n.nspname=($1::text)::name AND c.relname=($2::text)::name";
pub const SQL_TABLE_NCOLS: &str = "SELECT count(*) FROM information_schema.columns \
 WHERE table_schema=($1::text) AND table_name=($2::text)";

#[derive(Clone, Debug, PartialEq)]
pub struct DbCol {
    pub name: String,
    pub type_: String,
    pub nullable: bool,
    pub default: String,
    pub comment: String,
}

#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub columns: Vec<DbCol>,
    pub pk: Vec<String>,
    pub estimated: i64,
}

impl Meta {
    pub fn col_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
    }
}

pub fn ident(name: &str) -> String {
    qi(name)
}

/// `_pg_type`: format_type-строка как цель явного каста `($n::text)::T`.
pub fn pg_type(t: &str) -> &str {
    t
}

// ---------- литералы ----------

/// Литерал значения фильтра/поиска.
#[derive(Clone, Debug, PartialEq)]
pub enum Lit {
    Null,
    Bool(bool),
    /// целое в каноническом виде (произвольной длины)
    Int(String),
    Float(f64),
    Str(String),
}

/// `_literal`. Бэкслеши больше не молчаливо искажаются при
/// `standard_conforming_strings=off` (D-LIT): строка с `\` уходит как E'…'.
pub fn literal(v: &Lit) -> String {
    match v {
        Lit::Null => "NULL".into(),
        Lit::Bool(b) => (if *b { "true" } else { "false" }).into(),
        Lit::Int(s) => s.clone(),
        Lit::Float(f) => py_float(*f),
        Lit::Str(s) => str_literal(s),
    }
}

pub fn str_literal(s: &str) -> String {
    let q = s.replace('\'', "''");
    if s.contains('\\') {
        format!("E'{}'", q.replace('\\', "\\\\"))
    } else {
        format!("'{q}'")
    }
}

// ---------- серверный фильтр ----------

fn ident_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[\p{L}_][\p{L}\p{N}_$]*").unwrap())
}

/// `_split`: разбивка по запятым вне одинарных кавычек.
pub fn split(text: &str) -> Vec<String> {
    // В python запятые внутри скобок тоже разбивали условие, и `IN (1, 2)`
    // никогда не работал; здесь скобки учитываются.
    let (mut parts, mut cur, mut in_q, mut depth) = (vec![], String::new(), false, 0i32);
    for ch in text.chars() {
        if ch == '\'' {
            in_q = !in_q;
            cur.push(ch);
        } else if !in_q && (ch == '(' || ch == ')') {
            depth += if ch == '(' { 1 } else { -1 };
            cur.push(ch);
        } else if ch == ',' && !in_q && depth <= 0 {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    parts
}

fn norm_int(s: &str) -> String {
    let (neg, d) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let t = d.trim_start_matches('0');
    if t.is_empty() {
        "0".into()
    } else if neg {
        format!("-{t}")
    } else {
        t.to_string()
    }
}

/// `_parse_literal`.
pub fn parse_literal(raw: &str) -> Result<Lit, String> {
    static INT: OnceLock<Regex> = OnceLock::new();
    static FLT: OnceLock<Regex> = OnceLock::new();
    let int = INT.get_or_init(|| Regex::new(r"^-?\d+$").unwrap());
    let flt = FLT.get_or_init(|| Regex::new(r"^-?\d+\.\d+([eE][+-]?\d+)?$").unwrap());
    let s = raw.trim();
    if s.is_empty() {
        return Err("пустое значение".into());
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return Ok(Lit::Str(s[1..s.len() - 1].replace("''", "'")));
    }
    if s.starts_with('\'') && s.len() == 1 {
        // python: s[1:-1] от одиночной кавычки = ''
        return Ok(Lit::Str(String::new()));
    }
    match s.to_uppercase().as_str() {
        "NULL" => return Ok(Lit::Null),
        "TRUE" => return Ok(Lit::Bool(true)),
        "FALSE" => return Ok(Lit::Bool(false)),
        _ => {}
    }
    if int.is_match(s) {
        return Ok(Lit::Int(norm_int(s)));
    }
    if flt.is_match(s) {
        if let Ok(f) = s.parse::<f64>() {
            return Ok(Lit::Float(f));
        }
    }
    Ok(Lit::Str(s.to_string()))
}

/// `_build_where`: `id > 10, name LIKE 'A%'` -> AND-цепочка.
pub fn build_where(filter_text: &str, columns: &[DbCol]) -> Result<String, String> {
    static OP: OnceLock<Regex> = OnceLock::new();
    let op_re =
        OP.get_or_init(|| Regex::new(r"(?is)^(<=|>=|!=|<>|=|>|<|LIKE|ILIKE|IN)(.*)$").unwrap());
    let mut parts: Vec<String> = vec![];
    for raw in split(filter_text) {
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        let m = ident_re()
            .find(s)
            .ok_or_else(|| format!("Некорректный фильтр: «{raw}»"))?;
        let col = m.as_str();
        if !columns.iter().any(|c| c.name == col) {
            return Err(format!("Колонка «{col}» не найдена в таблице"));
        }
        let rest = s[m.end()..].trim();
        let norm_rest = rest
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_uppercase();
        if norm_rest == "IS NULL" {
            parts.push(format!("{} IS NULL", ident(col)));
            continue;
        }
        if norm_rest == "IS NOT NULL" {
            parts.push(format!("{} IS NOT NULL", ident(col)));
            continue;
        }
        let caps = op_re.captures(rest).ok_or_else(|| {
            format!(
                "Неизвестный оператор в «{raw}» (разрешены: = != > < >= <= LIKE ILIKE IN IS NULL)"
            )
        })?;
        let op = caps[1].to_uppercase();
        let val = caps[2].trim();
        match op.as_str() {
            "IN" => {
                if !(val.starts_with('(') && val.ends_with(')')) || val.len() < 2 {
                    return Err(format!("IN требует список в скобках: «{raw}»"));
                }
                let mut items = vec![];
                for x in split(&val[1..val.len() - 1]) {
                    items.push(parse_literal(&x)?);
                }
                if items.is_empty() {
                    return Err(format!("Пустой список IN: «{raw}»"));
                }
                parts.push(format!(
                    "{} IN ({})",
                    ident(col),
                    items.iter().map(literal).collect::<Vec<_>>().join(", ")
                ));
            }
            "LIKE" | "ILIKE" => {
                parts.push(format!(
                    "{} {} {}",
                    ident(col),
                    op,
                    literal(&parse_literal(val)?)
                ));
            }
            _ => {
                let o = if op == "<>" { "!=" } else { op.as_str() };
                parts.push(format!(
                    "{} {} {}",
                    ident(col),
                    o,
                    literal(&parse_literal(val)?)
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err("пустой фильтр".into());
    }
    Ok(parts.join(" AND "))
}

/// `_search_where`: подстрочный ILIKE по всем/одной колонке через `::text`.
pub fn search_where(text: &str, columns: &[DbCol], only_col: Option<&str>) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let names: Vec<&str> = match only_col {
        Some(c) => vec![c],
        None => columns.iter().map(|c| c.name.as_str()).collect(),
    };
    if names.is_empty() {
        return None;
    }
    let mut esc = String::with_capacity(text.len() + 2);
    esc.push('%');
    for ch in text.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            esc.push('\\');
        }
        esc.push(ch);
    }
    esc.push('%');
    let lit = str_literal(&esc);
    let bs = str_literal("\\");
    let parts: Vec<String> = names
        .iter()
        .map(|n| format!("{}::text ILIKE {} ESCAPE {}", ident(n), lit, bs))
        .collect();
    Some(format!("({})", parts.join(" OR ")))
}

/// Быстрые фильтры.
pub fn quick_empty_where(columns: &[DbCol], only_col: Option<&str>) -> Option<String> {
    let names: Vec<&str> = match only_col {
        Some(c) => vec![c],
        None => columns.iter().map(|c| c.name.as_str()).collect(),
    };
    if names.is_empty() {
        return None;
    }
    let mut parts = vec![];
    for n in names {
        let id = ident(n);
        parts.push(format!("{id} IS NULL"));
        parts.push(format!("{id}::text = ''"));
    }
    Some(format!("({})", parts.join(" OR ")))
}

pub fn quick_filled_where(columns: &[DbCol], only_col: Option<&str>) -> Option<String> {
    let names: Vec<&str> = match only_col {
        Some(c) => vec![c],
        None => columns.iter().map(|c| c.name.as_str()).collect(),
    };
    if names.is_empty() {
        return None;
    }
    let parts: Vec<String> = names
        .iter()
        .map(|n| {
            let id = ident(n);
            format!("({id} IS NOT NULL AND {id}::text <> '')")
        })
        .collect();
    Some(format!("({})", parts.join(" AND ")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quick {
    Empty,
    Filled,
}

pub fn quick_where(q: Option<Quick>, columns: &[DbCol], only_col: Option<&str>) -> Option<String> {
    match q? {
        Quick::Empty => quick_empty_where(columns, only_col),
        Quick::Filled => quick_filled_where(columns, only_col),
    }
}

/// Условия фильтр + поиск + quick, склеенные через AND (как в `_load_page`).
pub fn combine_where(
    filter_text: &str,
    search_text: &str,
    search_col: Option<&str>,
    quick: Option<Quick>,
    columns: &[DbCol],
) -> Result<Option<String>, String> {
    let mut clauses = vec![];
    if !filter_text.trim().is_empty() {
        clauses.push(build_where(filter_text, columns)?);
    }
    if let Some(s) = search_where(search_text.trim(), columns, search_col) {
        clauses.push(s);
    }
    if let Some(q) = quick_where(quick, columns, search_col) {
        clauses.push(q);
    }
    Ok(if clauses.is_empty() {
        None
    } else {
        Some(clauses.join(" AND "))
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub column: String,
    pub desc: bool,
}

impl Order {
    pub fn dir(&self) -> &'static str {
        if self.desc {
            "DESC"
        } else {
            "ASC"
        }
    }
}

/// Сортировка запроса страницы: обычная или заполнитель «первый PK DESC».
#[derive(Clone, Debug, PartialEq)]
pub enum PageOrder {
    None,
    By(Order),
    /// `('__pk__', 'DESC')` — «Последние 20»
    LastByPk,
}

/// `_sel_query`.
pub fn sel_query(
    schema: &str,
    table: &str,
    columns: &[DbCol],
    where_: Option<&str>,
    order: Option<&Order>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> String {
    let cols = columns
        .iter()
        .map(|c| ident(&c.name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut q = format!("SELECT {cols} FROM {}.{}", ident(schema), ident(table));
    if let Some(w) = where_ {
        q.push_str(" WHERE ");
        q.push_str(w);
    }
    if let Some(o) = order {
        q.push_str(&format!(" ORDER BY {} {}", ident(&o.column), o.dir()));
    }
    if let Some(l) = limit {
        q.push_str(&format!(" LIMIT {} OFFSET {}", l, offset.unwrap_or(0)));
    }
    q
}

// ---------- мета и страница ----------

/// `_load_meta`.
pub fn load_meta(conn: &Conn, schema: &str, table: &str) -> DbResult<Meta> {
    if conn.cancelled() {
        return Err(DbError("отменено".into()));
    }
    let qname = qtable(schema, table);
    let rows = conn.query_full(SQL_COLUMNS, &[Some(qname.clone())])?.rows;
    let columns = rows
        .iter()
        .map(|r| DbCol {
            name: r[0].as_str(),
            type_: r[1].as_str(),
            nullable: r[2].as_bool().unwrap_or(true),
            default: r[3].as_str(),
            comment: r[4].as_str(),
        })
        .collect();
    let pk = conn
        .query_full(SQL_PK, &[Some(qname)])?
        .rows
        .iter()
        .map(|r| r[0].as_str())
        .collect();
    let est = conn
        .query_full(SQL_ESTIMATED, &[Some(schema.into()), Some(table.into())])?
        .rows
        .first()
        .and_then(|r| r[0].as_i64())
        .unwrap_or(0);
    Ok(Meta {
        columns,
        pk,
        estimated: est.max(0),
    })
}

pub struct PageRequest {
    pub schema: String,
    pub table: String,
    pub limit: Option<i64>,
    pub offset: i64,
    pub order: PageOrder,
    pub filter_text: String,
    pub search_text: String,
    pub search_col: Option<String>,
    pub quick: Option<Quick>,
}

pub struct Page {
    pub meta: Meta,
    pub rows: Vec<Vec<CellValue>>,
    pub count: i64,
    pub truncated: bool,
}

/// `_load_page`.
pub fn load_page(conn: &Conn, req: &PageRequest) -> DbResult<Page> {
    let meta = load_meta(conn, &req.schema, &req.table)?;
    // «Последние 20»: первый PK в обратную сторону (PK становится известен тут)
    let order: Option<Order> = match &req.order {
        PageOrder::None => None,
        PageOrder::By(o) => Some(o.clone()),
        PageOrder::LastByPk => meta.pk.first().map(|c| Order {
            column: c.clone(),
            desc: true,
        }),
    };
    let where_ = combine_where(
        &req.filter_text,
        &req.search_text,
        req.search_col.as_deref(),
        req.quick,
        &meta.columns,
    )
    .map_err(DbError)?;
    // «Все» читает не больше потолка + 1 строка (чтобы честно узнать усечение),
    // а не всю таблицу в память.
    let fetch_limit = req.limit.or(Some(MAX_TABLE_ROWS as i64 + 1));
    let sql = sel_query(
        &req.schema,
        &req.table,
        &meta.columns,
        where_.as_deref(),
        order.as_ref(),
        fetch_limit,
        Some(if req.limit.is_some() { req.offset } else { 0 }),
    );
    let mut rows = conn.query(&sql)?.rows;
    let mut truncated = false;
    if req.limit.is_none() && rows.len() > MAX_TABLE_ROWS {
        rows.truncate(MAX_TABLE_ROWS);
        truncated = true;
    }
    let count = match &where_ {
        Some(w) => conn
            .query(&format!(
                "SELECT count(*) FROM {}.{} WHERE {}",
                ident(&req.schema),
                ident(&req.table),
                w
            ))?
            .rows[0][0]
            .as_i64()
            .unwrap_or(0),
        None => meta.estimated,
    };
    Ok(Page {
        meta,
        rows,
        count,
        truncated,
    })
}

// ---------- запись (UPDATE / DELETE / INSERT) ----------

#[derive(Clone, Debug)]
pub struct RowUpdate {
    /// значения PK строки (параметры), порядок = meta.pk
    pub key: Vec<Option<String>>,
    /// (индекс колонки, параметр)
    pub cells: Vec<(usize, Option<String>)>,
}

/// UPDATE/DELETE построчно, **в одной транзакции** (U-D9): либо всё, либо ничего.
pub fn run_updates(
    conn: &Conn,
    schema: &str,
    table: &str,
    columns: &[DbCol],
    pk: &[String],
    updates: &[RowUpdate],
) -> DbResult<u64> {
    let qt = format!("{}.{}", ident(schema), ident(table));
    let types: std::collections::HashMap<&str, &str> = columns
        .iter()
        .map(|c| (c.name.as_str(), pg_type(&c.type_)))
        .collect();
    conn.batch_execute("BEGIN")?;
    let res = (|| -> DbResult<u64> {
        let mut n = 0;
        for u in updates {
            let sets = u
                .cells
                .iter()
                .enumerate()
                .map(|(i, (c, _))| {
                    let nm = &columns[*c].name;
                    format!(
                        "{} = (($ {}::text)::{})",
                        ident(nm),
                        i + 1,
                        types[nm.as_str()]
                    )
                    .replace("$ ", "$")
                })
                .collect::<Vec<_>>()
                .join(", ");
            let cond = pk
                .iter()
                .enumerate()
                .map(|(j, p)| {
                    format!(
                        "{} = (($ {}::text)::{})",
                        ident(p),
                        u.cells.len() + j + 1,
                        types[p.as_str()]
                    )
                    .replace("$ ", "$")
                })
                .collect::<Vec<_>>()
                .join(" AND ");
            let mut params: Vec<Option<String>> = u.cells.iter().map(|(_, v)| v.clone()).collect();
            params.extend(u.key.iter().cloned());
            n += conn.execute_params(&format!("UPDATE {qt} SET {sets} WHERE {cond}"), &params)?;
        }
        Ok(n)
    })();
    finish_tx(conn, res)
}

pub fn run_deletes(
    conn: &Conn,
    schema: &str,
    table: &str,
    columns: &[DbCol],
    pk: &[String],
    keys: &[Vec<Option<String>>],
) -> DbResult<u64> {
    let qt = format!("{}.{}", ident(schema), ident(table));
    let types: std::collections::HashMap<&str, &str> = columns
        .iter()
        .map(|c| (c.name.as_str(), pg_type(&c.type_)))
        .collect();
    conn.batch_execute("BEGIN")?;
    let res = (|| -> DbResult<u64> {
        let mut n = 0;
        let cond = pk
            .iter()
            .enumerate()
            .map(|(j, p)| {
                format!(
                    "{} = (($ {}::text)::{})",
                    ident(p),
                    j + 1,
                    types[p.as_str()]
                )
                .replace("$ ", "$")
            })
            .collect::<Vec<_>>()
            .join(" AND ");
        for key in keys {
            n += conn.execute_params(&format!("DELETE FROM {qt} WHERE {cond}"), key)?;
        }
        Ok(n)
    })();
    finish_tx(conn, res)
}

fn finish_tx(conn: &Conn, res: DbResult<u64>) -> DbResult<u64> {
    match res {
        Ok(n) => {
            conn.batch_execute("COMMIT")?;
            Ok(n)
        }
        Err(e) => {
            let _ = conn.batch_execute("ROLLBACK");
            Err(e)
        }
    }
}

/// Порции вставки: параметров не больше лимита протокола (65535).
pub const INSERT_BATCH_ROWS: usize = 500;
const MAX_PARAMS: usize = 60_000;

/// `_insert_batch`: параметризованный многострочный INSERT
/// (`(($n::text)::T)` вместо инлайн-литералов — снимает D-LIT).
/// Транзакцией управляет вызывающий (одна на весь импорт, U-D4).
pub fn insert_batch(
    conn: &Conn,
    qtable_: &str,
    cols_sql: &str,
    rows: &[Vec<Option<String>>],
    col_types: &[String],
) -> DbResult<usize> {
    if rows.is_empty() {
        return Ok(0);
    }
    let per_chunk = (MAX_PARAMS / col_types.len().max(1)).clamp(1, INSERT_BATCH_ROWS);
    let mut inserted = 0;
    for chunk in rows.chunks(per_chunk) {
        let mut params: Vec<Option<String>> = Vec::with_capacity(chunk.len() * col_types.len());
        let mut values = Vec::with_capacity(chunk.len());
        for row in chunk {
            let mut cells = Vec::with_capacity(row.len());
            for (v, t) in row.iter().zip(col_types) {
                match v {
                    None => cells.push("NULL".to_string()),
                    Some(s) => {
                        params.push(Some(s.clone()));
                        cells.push(format!("(${}::text)::{}", params.len(), pg_type(t)));
                    }
                }
            }
            values.push(format!("({})", cells.join(", ")));
        }
        let sql = format!(
            "INSERT INTO {qtable_} ({cols_sql}) VALUES {}",
            values.join(", ")
        );
        conn.execute_params(&sql, &params)?;
        inserted += chunk.len();
    }
    Ok(inserted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(names: &[&str]) -> Vec<DbCol> {
        names
            .iter()
            .map(|n| DbCol {
                name: n.to_string(),
                type_: "text".into(),
                nullable: true,
                default: String::new(),
                comment: String::new(),
            })
            .collect()
    }

    #[test]
    fn where_operators() {
        let c = cols(&["id", "name", "d"]);
        assert_eq!(build_where("id > 10", &c).unwrap(), "\"id\" > 10");
        assert_eq!(build_where("id<>5", &c).unwrap(), "\"id\" != 5");
        assert_eq!(
            build_where("id >= 1, name LIKE 'A%'", &c).unwrap(),
            "\"id\" >= 1 AND \"name\" LIKE 'A%'"
        );
        assert_eq!(
            build_where("name ilike 'x''y'", &c).unwrap(),
            "\"name\" ILIKE 'x''y'"
        );
        assert_eq!(build_where("d IS NULL", &c).unwrap(), "\"d\" IS NULL");
        assert_eq!(
            build_where("d is not null", &c).unwrap(),
            "\"d\" IS NOT NULL"
        );
        assert_eq!(
            build_where("id IN (1, 2, 3)", &c).unwrap(),
            "\"id\" IN (1, 2, 3)"
        );
        assert_eq!(
            build_where("name IN ('a,b', 'c')", &c).unwrap(),
            "\"name\" IN ('a,b', 'c')"
        );
        assert_eq!(build_where("id = 1.5", &c).unwrap(), "\"id\" = 1.5");
        assert_eq!(build_where("id = true", &c).unwrap(), "\"id\" = true");
        assert_eq!(build_where("name = null", &c).unwrap(), "\"name\" = NULL");
        assert_eq!(build_where("id = 007", &c).unwrap(), "\"id\" = 7");
    }

    #[test]
    fn where_errors() {
        let c = cols(&["id"]);
        assert!(build_where("zzz = 1", &c)
            .unwrap_err()
            .contains("не найдена"));
        assert!(build_where("= 1", &c)
            .unwrap_err()
            .contains("Некорректный фильтр"));
        assert!(build_where("id ~ 1", &c)
            .unwrap_err()
            .contains("Неизвестный оператор"));
        assert!(build_where("id IN 1", &c)
            .unwrap_err()
            .contains("IN требует"));
        assert!(build_where("id IN ()", &c)
            .unwrap_err()
            .contains("Пустой список"));
        assert!(build_where("id =", &c)
            .unwrap_err()
            .contains("пустое значение"));
        assert_eq!(build_where(" , ", &c).unwrap_err(), "пустой фильтр");
    }

    #[test]
    fn literal_escaping() {
        assert_eq!(literal(&Lit::Str("O'Reilly".into())), "'O''Reilly'");
        assert_eq!(literal(&Lit::Str("a\\nb".into())), "E'a\\\\nb'");
        assert_eq!(
            literal(&Lit::Str("Касса №1 'тест'".into())),
            "'Касса №1 ''тест'''"
        );
        assert_eq!(literal(&Lit::Null), "NULL");
        assert_eq!(literal(&Lit::Bool(true)), "true");
    }

    #[test]
    fn search_escapes_wildcards() {
        let c = cols(&["a", "b"]);
        let s = search_where("50%_x", &c, None).unwrap();
        assert_eq!(
            s,
            "(\"a\"::text ILIKE E'%50\\\\%\\\\_x%' ESCAPE E'\\\\' OR \"b\"::text ILIKE E'%50\\\\%\\\\_x%' ESCAPE E'\\\\')"
        );
        let one = search_where("dns", &c, Some("b")).unwrap();
        assert_eq!(one, "(\"b\"::text ILIKE '%dns%' ESCAPE E'\\\\')");
        assert_eq!(search_where("  ", &c, None), None);
    }

    #[test]
    fn quick_filters() {
        let c = cols(&["a", "b"]);
        assert_eq!(
            quick_empty_where(&c, None).unwrap(),
            "(\"a\" IS NULL OR \"a\"::text = '' OR \"b\" IS NULL OR \"b\"::text = '')"
        );
        assert_eq!(
            quick_filled_where(&c, Some("a")).unwrap(),
            "((\"a\" IS NOT NULL AND \"a\"::text <> ''))"
        );
        assert_eq!(quick_empty_where(&[], None), None);
    }

    #[test]
    fn select_query() {
        let c = cols(&["id", "n"]);
        let o = Order {
            column: "id".into(),
            desc: true,
        };
        assert_eq!(
            sel_query("public", "t", &c, Some("\"id\" > 1"), Some(&o), Some(100), Some(200)),
            "SELECT \"id\", \"n\" FROM \"public\".\"t\" WHERE \"id\" > 1 ORDER BY \"id\" DESC LIMIT 100 OFFSET 200"
        );
        assert_eq!(
            sel_query("s", "t", &c, None, None, None, None),
            "SELECT \"id\", \"n\" FROM \"s\".\"t\""
        );
    }

    #[test]
    fn combined() {
        let c = cols(&["id", "n"]);
        let w = combine_where("id > 1", "x", None, Some(Quick::Empty), &c)
            .unwrap()
            .unwrap();
        assert!(w.starts_with("\"id\" > 1 AND (\"id\"::text ILIKE '%x%'"));
        assert!(w.contains(") AND (\"id\" IS NULL"));
        assert_eq!(combine_where("", "", None, None, &c).unwrap(), None);
    }

    #[test]
    fn catalog_text_matches_python() {
        assert!(SQL_TABLES.contains("c.relkind IN ('r','p','v','m')"));
        assert!(SQL_PK.contains("array_position(i.indkey,a.attnum)"));
        assert_eq!(
            SQL_DATABASES,
            "SELECT datname FROM pg_database WHERE NOT datistemplate ORDER BY 1"
        );
    }
}
