//! Ручной запуск: PGHOST PGPORT PGUSER PGPASSWORD PGDATABASE (необязательные).
fn main() {
    let env = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
    let data_dir = std::env::temp_dir().join("dbviewer");
    std::fs::create_dir_all(&data_dir).unwrap();
    let pw = env("PGPASSWORD", "");
    dbviewer::DbViewer::new(dbviewer::ViewerParams {
        host: env("PGHOST", "127.0.0.1"),
        port: env("PGPORT", "5432").parse().unwrap_or(5432),
        user: env("PGUSER", "postgres"),
        passwords: if pw.is_empty() { vec![] } else { vec![pw] },
        database: std::env::var("PGDATABASE").ok(),
        data_dir,
        audit: None,
    })
    .unwrap()
    .run()
    .unwrap();
}
