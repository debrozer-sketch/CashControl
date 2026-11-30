//! Интеграционные тесты против живого PostgreSQL (PG_TEST_PORT, по умолчанию 54329).
use dbviewer::db::*;
use dbviewer::format::fmt;
use dbviewer::sql::*;
use dbviewer::value::CellValue;
use std::sync::mpsc;

fn factory() -> ConnFactory {
    let port: u16 = std::env::var("PG_TEST_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(54329);
    // Первый кандидат заведомо неверный (перебор паролей), второй —
    // реальный пароль сервера: на trust-сервере это пустая строка.
    let good = std::env::var("PG_TEST_PASSWORD").unwrap_or_default();
    ConnFactory::new(
        "127.0.0.1",
        port,
        "postgres",
        vec!["wrong".into(), good],
        Some("postgres"),
    )
}

fn run<T: Send + 'static>(
    work: impl FnOnce(&Conn) -> DbResult<T> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    spawn_job(factory(), None, work, move |r| {
        tx.send(r).unwrap();
    });
    rx.recv_timeout(std::time::Duration::from_secs(60))
        .expect("job timeout")
}

#[test]
fn types_roundtrip() {
    let rows = run(|c| {
        Ok(c.query(
            "SELECT 1::int2, 2::int4, 3::int8, 1.5::float8, 0.1::float4, 12.50::numeric(10,2), -0.0001::numeric, \
             true, 'привет'::text, 'x'::varchar(5), '2026-05-06'::date, '10:20:30'::time, \
             '2026-05-06 01:02:03'::timestamp, '2026-05-06 01:02:03+03'::timestamptz, \
             '{\"a\": [1, 2]}'::jsonb, '{\"b\":1}'::json, '\\xdead'::bytea, \
             '12345678-1234-1234-1234-123456789abc'::uuid, ARRAY[1,2,NULL]::int4[], ARRAY['a','b']::text[], \
             '1 day 02:03:04'::interval, '10.1.2.3'::inet, NULL::int4, 123456789012345678901234567890.123::numeric")?
            .rows
            .remove(0))
    })
    .unwrap();
    let t: Vec<String> = rows.iter().map(fmt).collect();
    assert_eq!(t[0], "1");
    assert_eq!(t[3], "1.5");
    assert_eq!(t[4], "0.1");
    assert_eq!(t[5], "12.50");
    assert_eq!(t[6], "-0.0001");
    assert_eq!(t[7], "true");
    assert_eq!(t[8], "привет");
    assert_eq!(t[10], "2026-05-06");
    assert_eq!(t[11], "10:20:30");
    assert_eq!(t[12], "2026-05-06 01:02:03");
    // timestamptz показывается в UTC (SET TimeZone='UTC')
    assert_eq!(t[13], "2026-05-05 22:02:03");
    assert_eq!(t[14], r#"{"a": [1, 2]}"#);
    assert_eq!(t[15], r#"{"b": 1}"#);
    assert_eq!(t[16], "\\xdead");
    assert_eq!(t[17], "12345678-1234-1234-1234-123456789abc");
    assert_eq!(t[18], "[1, 2, null]");
    assert_eq!(t[19], r#"["a", "b"]"#);
    assert_eq!(t[20], "1 day 02:03:04");
    assert_eq!(t[21], "10.1.2.3");
    assert_eq!(t[22], "NULL");
    assert_eq!(t[23], "123456789012345678901234567890.123");
    assert!(matches!(rows[22], CellValue::Null));
}

#[test]
fn wrong_password_then_empty_works_and_error_text() {
    assert!(run(|c| Ok(c.sess.is_connected())).unwrap());
    let f = ConnFactory::new("127.0.0.1", 1, "postgres", vec![], None);
    let (tx, rx) = mpsc::channel();
    spawn_job(f, None, |_c| Ok(()), move |r| tx.send(r).unwrap());
    let e = rx.recv().unwrap().unwrap_err();
    assert!(
        e.starts_with("Нет соединения с postgres@127.0.0.1:1/postgres:"),
        "{e}"
    );
}

#[test]
fn page_filters_edits_import_export() {
    run(|c| {
        c.batch_execute(
            "DROP SCHEMA IF EXISTS vt CASCADE; CREATE SCHEMA vt;
             CREATE TABLE vt.items (a int, b text, c numeric(8,2), d timestamptz, j jsonb, PRIMARY KEY (a, b));
             INSERT INTO vt.items SELECT g, 'n' || g, g * 1.25, '2026-01-01 00:00:00+00'::timestamptz + g * interval '1 hour', jsonb_build_object('k', g)
             FROM generate_series(1, 120) g;
             INSERT INTO vt.items VALUES (500, 'o''k', NULL, NULL, NULL), (501, '', 1, NULL, '[1]');
             CREATE TABLE vt.nopk (x int);",
        )
    })
    .unwrap();

    // мета + составной PK
    let meta = run(|c| load_meta(c, "vt", "items")).unwrap();
    assert_eq!(meta.pk, vec!["a", "b"]);
    assert_eq!(meta.columns.len(), 5);
    assert_eq!(meta.columns[2].type_, "numeric(8,2)");
    let nopk = run(|c| load_meta(c, "vt", "nopk")).unwrap();
    assert!(nopk.pk.is_empty());

    let req =
        |limit: Option<i64>, offset: i64, order: PageOrder, f: &str, s: &str, q: Option<Quick>| {
            PageRequest {
                schema: "vt".into(),
                table: "items".into(),
                limit,
                offset,
                order,
                filter_text: f.into(),
                search_text: s.into(),
                search_col: None,
                quick: q,
            }
        };
    let p = run(move |c| load_page(c, &req(Some(50), 50, PageOrder::None, "", "", None))).unwrap();
    assert_eq!(p.rows.len(), 50);
    let p =
        run(move |c| load_page(c, &req(Some(20), 0, PageOrder::LastByPk, "", "", None))).unwrap();
    assert_eq!(p.rows.len(), 20);
    assert_eq!(fmt(&p.rows[0][0]), "501");
    // фильтр: IN-список, LIKE, IS NULL
    let p = run(move |c| {
        load_page(
            c,
            &req(
                Some(100),
                0,
                PageOrder::None,
                "a IN (1, 2, 3), b LIKE 'n%'",
                "",
                None,
            ),
        )
    })
    .unwrap();
    assert_eq!(p.count, 3);
    let p = run(move |c| {
        load_page(
            c,
            &req(Some(100), 0, PageOrder::None, "d IS NULL", "", None),
        )
    })
    .unwrap();
    assert_eq!(p.count, 2);
    // поиск по подстроке (в т.ч. jsonb::text) и спецсимволам
    let p =
        run(move |c| load_page(c, &req(Some(100), 0, PageOrder::None, "", "o'k", None))).unwrap();
    assert_eq!(p.count, 1);
    let p = run(move |c| load_page(c, &req(Some(100), 0, PageOrder::None, "", "%", None))).unwrap();
    assert_eq!(p.count, 0, "процент — не шаблон");
    let p = run(move |c| load_page(c, &req(Some(100), 0, PageOrder::None, "", "\"k\": 7", None)))
        .unwrap();
    assert!(p.count >= 1);
    // быстрый фильтр «Пустые»
    let p = run(move |c| {
        load_page(
            c,
            &req(Some(100), 0, PageOrder::None, "", "", Some(Quick::Empty)),
        )
    })
    .unwrap();
    assert_eq!(p.count, 2);
    // «Все»: без лимита, не усечено
    let p = run(move |c| load_page(c, &req(None, 0, PageOrder::None, "", "", None))).unwrap();
    assert_eq!(p.rows.len(), 122);
    assert!(!p.truncated);

    // UPDATE по составному PK, одной транзакцией, mismatch = 0
    let m2 = meta.clone();
    let n = run(move |c| {
        run_updates(
            c,
            "vt",
            "items",
            &m2.columns,
            &m2.pk,
            &[
                RowUpdate {
                    key: vec![Some("1".into()), Some("n1".into())],
                    cells: vec![(2, Some("99.50".into())), (4, Some("{\"z\": 1}".into()))],
                },
                RowUpdate {
                    key: vec![Some("999".into()), Some("zz".into())],
                    cells: vec![(2, None)],
                },
            ],
        )
    })
    .unwrap();
    assert_eq!(n, 1);
    let v = run(|c| {
        Ok(c.query("SELECT c::text, j::text FROM vt.items WHERE a=1")?
            .rows
            .remove(0))
    })
    .unwrap();
    assert_eq!(
        (fmt(&v[0]), fmt(&v[1])),
        ("99.50".into(), "{\"z\": 1}".into())
    );
    // откат при ошибке типа: ничего не применилось
    let m2 = meta.clone();
    let e = run(move |c| {
        run_updates(
            c,
            "vt",
            "items",
            &m2.columns,
            &m2.pk,
            &[
                RowUpdate {
                    key: vec![Some("2".into()), Some("n2".into())],
                    cells: vec![(2, Some("5.00".into()))],
                },
                RowUpdate {
                    key: vec![Some("3".into()), Some("n3".into())],
                    cells: vec![(2, Some("абв".into()))],
                },
            ],
        )
    });
    assert!(e.is_err());
    let v = run(|c| {
        Ok(c.query("SELECT c::text FROM vt.items WHERE a=2")?
            .rows
            .remove(0))
    })
    .unwrap();
    assert_eq!(
        fmt(&v[0]),
        "2.50",
        "первая правка откатилась вместе со второй"
    );

    // DELETE
    let m2 = meta.clone();
    let n = run(move |c| {
        run_deletes(
            c,
            "vt",
            "items",
            &m2.columns,
            &m2.pk,
            &[vec![Some("500".into()), Some("o'k".into())]],
        )
    })
    .unwrap();
    assert_eq!(n, 1);

    // INSERT параметризованно + атомарность: плохая строка в конце -> ничего
    let ok = run(|c| {
        c.batch_execute("BEGIN")?;
        let r = insert_batch(
            c,
            "\"vt\".\"items\"",
            "\"a\", \"b\", \"c\"",
            &[
                vec![
                    Some("1000".into()),
                    Some("back\\slash 'q'".into()),
                    Some("1.10".into()),
                ],
                vec![Some("1001".into()), Some("".into()), None],
            ],
            &["integer".into(), "text".into(), "numeric(8,2)".into()],
        );
        c.batch_execute("COMMIT")?;
        r
    })
    .unwrap();
    assert_eq!(ok, 2);
    let v = run(|c| {
        Ok(c.query("SELECT b FROM vt.items WHERE a=1000")?
            .rows
            .remove(0))
    })
    .unwrap();
    assert_eq!(
        fmt(&v[0]),
        "back\\slash 'q'",
        "бэкслеш и кавычки не искажаются (D-LIT)"
    );
    let bad = run(|c| {
        c.batch_execute("BEGIN")?;
        let r = insert_batch(
            c,
            "\"vt\".\"items\"",
            "\"a\", \"b\"",
            &[
                vec![Some("2000".into()), Some("ok".into())],
                vec![Some("не число".into()), Some("x".into())],
            ],
            &["integer".into(), "text".into()],
        );
        if r.is_err() {
            let _ = c.batch_execute("ROLLBACK");
        }
        r
    });
    assert!(bad.is_err());
    let v = run(|c| {
        Ok(c.query("SELECT count(*) FROM vt.items WHERE a=2000")?
            .rows
            .remove(0))
    })
    .unwrap();
    assert_eq!(fmt(&v[0]), "0");

    // консольные сценарии: запись / multi / ошибка
    let r = run(|c| c.query("UPDATE vt.items SET c = 1 WHERE a = 3")).unwrap();
    assert!(r.columns.is_empty());
    assert_eq!(r.affected, 1);
    run(|c| c.batch_execute("INSERT INTO vt.nopk VALUES (1); INSERT INTO vt.nopk VALUES (2)"))
        .unwrap();
    let e = run(|c| c.query("SELECT * FROM vt.no_such")).unwrap_err();
    assert!(e.contains("no_such"), "{e}");
}

#[test]
fn cancel_kills_long_query_quickly() {
    let (tx, rx) = mpsc::channel();
    let h = spawn_job(
        factory(),
        None,
        |c| c.query("SELECT pg_sleep(30)").map(|_| ()),
        move |r| {
            let _ = tx.send(r);
        },
    );
    std::thread::sleep(std::time::Duration::from_millis(800));
    let t0 = std::time::Instant::now();
    h.cancel();
    // отменённая задача результат не доставляет; поток должен завершиться быстро
    while h.is_running() && t0.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!h.is_running(), "поток не завершился после cancel");
    assert!(t0.elapsed().as_secs() < 5);
    assert!(rx.try_recv().is_err());
}
