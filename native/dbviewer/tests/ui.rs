//! Сквозной тест окна (headless backend Slint) против живого PostgreSQL.
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use dbviewer::db::{spawn_job, ConnFactory};
use dbviewer::value::CellValueExt;
use dbviewer::{DbViewer, ViewerParams};
use slint::{ComponentHandle, Model};

struct Sleep {
    done: Rc<Cell<bool>>,
    waker: Rc<RefCell<Option<Waker>>>,
    started: bool,
}
impl Future for Sleep {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.done.get() {
            return Poll::Ready(());
        }
        *self.waker.borrow_mut() = Some(cx.waker().clone());
        if !self.started {
            self.started = true;
            let (d, w) = (self.done.clone(), self.waker.clone());
            slint::Timer::single_shot(Duration::from_millis(60), move || {
                d.set(true);
                if let Some(w) = w.borrow_mut().take() {
                    w.wake();
                }
            });
        }
        Poll::Pending
    }
}
fn sleep() -> Sleep {
    Sleep {
        done: Rc::new(Cell::new(false)),
        waker: Rc::new(RefCell::new(None)),
        started: false,
    }
}
async fn wait(what: &str, cond: impl Fn() -> bool) {
    for _ in 0..400 {
        if cond() {
            return;
        }
        sleep().await;
    }
    panic!("таймаут ожидания: {what}");
}

fn port() -> u16 {
    std::env::var("PG_TEST_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(54329)
}

fn setup(q: &'static str) {
    let f = ConnFactory::new(
        "127.0.0.1",
        port(),
        "postgres",
        vec![
            "wrong".into(),
            std::env::var("PG_TEST_PASSWORD").unwrap_or_default(),
        ],
        Some("postgres"),
    );
    let (tx, rx) = std::sync::mpsc::channel();
    spawn_job(
        f,
        None,
        move |c| c.batch_execute(q),
        move |r| tx.send(r).unwrap(),
    );
    rx.recv().unwrap().unwrap()
}

fn sql(q: &'static str) -> Vec<Vec<String>> {
    let f = ConnFactory::new(
        "127.0.0.1",
        port(),
        "postgres",
        vec![
            "wrong".into(),
            std::env::var("PG_TEST_PASSWORD").unwrap_or_default(),
        ],
        Some("postgres"),
    );
    let (tx, rx) = std::sync::mpsc::channel();
    spawn_job(
        f,
        None,
        move |c| {
            Ok(c.query(q)?
                .rows
                .iter()
                .map(|r| r.iter().map(|v| v.as_str()).collect())
                .collect::<Vec<Vec<String>>>())
        },
        move |r| {
            tx.send(r).unwrap();
        },
    );
    rx.recv().unwrap().unwrap()
}

#[test]
fn full_window_flow() {
    i_slint_backend_testing::init_integration_test_with_system_time();
    setup("DROP TABLE IF EXISTS public.ui_items; CREATE TABLE public.ui_items(id serial primary key, name text, qty int);\
         INSERT INTO public.ui_items(name, qty) SELECT 'row' || g, g FROM generate_series(1,30) g");
    let dir = tempfile::tempdir().unwrap();
    let viewer = DbViewer::new(ViewerParams {
        host: "127.0.0.1".into(),
        port: port(),
        user: "postgres".into(),
        passwords: vec![
            "wrong".into(),
            std::env::var("PG_TEST_PASSWORD").unwrap_or_default(),
        ],
        database: Some("postgres".into()),
        data_dir: dir.path().to_path_buf(),
        audit: None,
    })
    .unwrap();
    viewer.show().unwrap();
    let ui = viewer.window().clone_strong();
    let failed: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let dir_path = dir.path().to_path_buf();
    slint::spawn_local(async move {
        // подключение, список баз и таблиц, метка версии
        wait("подключение", || ui.get_table_items().row_count() > 1).await;
        let host = ui.get_host_label().to_string();
        assert!(host.starts_with("postgres · "), "{host}");
        assert!(!host.contains("127.0.0.1") && !host.contains('@'), "учётные данные не должны светиться: {host}");
        assert!(!ui.get_has_tabs());
        // найти ui_items в списке и открыть (двойной клик)
        let items = ui.get_table_items();
        let idx = (0..items.row_count()).find(|i| items.row_data(*i).unwrap().name == "ui_items").expect("ui_items в списке");
        ui.invoke_table_activated(idx as i32);
        wait("вкладка", || ui.get_has_tabs()).await;
        wait("данные", || ui.get_rows().row_count() == 30).await;
        assert_eq!(ui.get_heads().row_count(), 3);
        assert_eq!(ui.get_tabs().row_data(0).unwrap().title, "ui_items");
        assert!(ui.get_lbl_page().contains("Стр. 1 / 1"), "{}", ui.get_lbl_page());
        assert!(!ui.get_save_enabled());
        // повторное открытие — активация, не вторая вкладка
        ui.invoke_table_activated(idx as i32);
        assert_eq!(ui.get_tabs().row_count(), 1);
        // правка ячейки: dirty, подсветка, кнопки
        let r0 = ui.get_rows().row_data(0).unwrap();
        assert!(!r0.cells.row_data(0).unwrap().editable, "PK не редактируется");
        assert!(r0.cells.row_data(1).unwrap().editable);
        ui.invoke_cell_commit(0, 1, "изменено".into());
        assert!(ui.get_save_enabled() && ui.get_cancel_enabled());
        let c = ui.get_rows().row_data(0).unwrap().cells.row_data(1).unwrap();
        assert!(c.dirty && c.text == "изменено");
        // возврат исходного текста снимает dirty
        ui.invoke_cell_commit(0, 1, "row1".into());
        assert!(!ui.get_save_enabled());
        // смена фильтра при правках спрашивает подтверждение
        ui.invoke_cell_commit(0, 1, "изменено".into());
        ui.set_filter_text("id > 25".into());
        ui.invoke_filter_edited("id > 25".into());
        ui.invoke_apply_filter();
        assert!(ui.get_confirm_open(), "ожидалось подтверждение потери правок");
        ui.invoke_confirm_result(false);
        assert!(!ui.get_confirm_open());
        assert_eq!(ui.get_rows().row_count(), 30, "отказ не трогает грид");
        // сохранить правку
        ui.invoke_save_edits();
        wait("сохранение", || !ui.get_panel_busy() && !ui.get_save_enabled() && ui.get_rows().row_count() == 30).await;
        assert_eq!(sql("SELECT name FROM public.ui_items WHERE id=1")[0][0], "изменено");
        // фильтр
        ui.invoke_apply_filter();
        wait("фильтр", || ui.get_rows().row_count() == 5).await;
        assert!(ui.get_lbl_total().contains("Найдено строк: 5"), "{}", ui.get_lbl_total());
        // сортировка: ASC -> DESC -> нет
        ui.invoke_header_clicked(2);
        wait("sort asc", || ui.get_heads().row_data(2).map(|h| h.sort) == Some(1) && ui.get_rows().row_count() == 5).await;
        ui.invoke_header_clicked(2);
        wait("sort desc", || ui.get_heads().row_data(2).map(|h| h.sort) == Some(2) && ui.get_rows().row_count() == 5).await;
        assert_eq!(ui.get_rows().row_data(0).unwrap().cells.row_data(2).unwrap().text, "30");
        ui.invoke_header_clicked(2);
        wait("sort off", || ui.get_heads().row_data(2).map(|h| h.sort) == Some(0) && ui.get_rows().row_count() == 5).await;
        // сброс
        ui.invoke_reset_filter();
        wait("сброс", || ui.get_rows().row_count() == 30).await;
        // поиск (серверный) и сообщение «не найдено»
        ui.set_search_text("row2".into());
        ui.invoke_search_edited("row2".into());
        ui.invoke_search_accepted();
        wait("поиск", || ui.get_rows().row_count() == 11 && ui.get_lbl_search().contains("найдено 11")).await;
        ui.set_search_text("zzz".into());
        ui.invoke_search_edited("zzz".into());
        ui.invoke_search_accepted();
        wait("не найдено", || ui.get_lbl_search_err()).await;
        ui.invoke_reset_search();
        wait("сброс поиска", || ui.get_rows().row_count() == 30).await;
        // «Последние 20»
        ui.invoke_size_selected(5);
        wait("last20", || ui.get_rows().row_count() == 20 && ui.get_lbl_page() == "Последние 20 строк").await;
        assert_eq!(ui.get_rows().row_data(19).unwrap().cells.row_data(0).unwrap().text, "30", "хронологический порядок");
        ui.invoke_size_selected(1);
        wait("size 100", || ui.get_rows().row_count() == 30).await;
        // удаление выделенных строк с подтверждением
        ui.invoke_cell_pressed(29, 1, false, false);
        ui.invoke_delete_rows();
        assert!(ui.get_confirm_open());
        assert!(ui.get_confirm_text().contains("Удалить 1 строк(и) из \"public\".\"ui_items\"? Действие необратимо."), "{}", ui.get_confirm_text());
        ui.invoke_confirm_result(true);
        wait("удаление", || ui.get_rows().row_count() == 29).await;
        assert_eq!(sql("SELECT count(*) FROM public.ui_items")[0][0], "29");
        // консоль: SELECT, подтверждение записи, multi, ошибка, история
        ui.set_console_open(true);
        ui.set_editor_text("select 1 as a, 'x' as b".into());
        ui.invoke_run();
        wait("select", || ui.get_result_text().starts_with("Строк: 1 (показано 1)")).await;
        assert_eq!(ui.get_res_heads().row_count(), 2);
        ui.set_editor_text("delete from public.ui_items where id = 2".into());
        ui.invoke_run();
        assert!(ui.get_confirm_open(), "DELETE требует подтверждения");
        ui.invoke_confirm_result(false);
        assert_eq!(sql("SELECT count(*) FROM public.ui_items")[0][0], "29");
        ui.invoke_run();
        ui.invoke_confirm_result(true);
        wait("delete", || ui.get_result_text().starts_with("OK · затронуто строк: 1")).await;
        ui.set_editor_text("select 1; select 2".into());
        ui.invoke_run();
        wait("multi", || ui.get_result_text().starts_with("OK · затронуто строк: 0")).await;
        ui.set_editor_text("select * from nope".into());
        ui.invoke_run();
        wait("ошибка", || ui.get_result_text().starts_with("Ошибка:")).await;
        let hist: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir_path.join("query_history.json")).unwrap()).unwrap();
        assert_eq!(hist[0], "select * from nope", "ошибочные запросы тоже в истории, голова — новая");
        assert_eq!(hist.as_array().unwrap().len(), 4);
        // Up из пустого редактора подставляет историю
        ui.set_editor_text("".into());
        assert!(ui.invoke_editor_key(1));
        assert_eq!(ui.get_editor_text(), "select 1 as a, 'x' as b", "первый Up — последний элемент списка (паритет python)");
        // закладки
        ui.set_editor_text("select 42".into());
        ui.invoke_bookmark_menu(10.0, 10.0);
        assert!(ui.get_menu_open());
        let n = ui.get_menu_items().row_count();
        ui.invoke_menu_picked((n - 2) as i32); // «Сохранить текущий SQL…»
        assert!(ui.get_input_open());
        ui.invoke_input_result(true, "моя".into());
        let bm: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir_path.join("saved_queries.json")).unwrap()).unwrap();
        assert_eq!(bm["моя"], "select 42");
        // комплитер
        ui.set_editor_text("sel".into());
        ui.invoke_set_cursor(3);
        wait("данные комплитера", || {
            ui.invoke_editor_key(4);
            ui.get_comp_open()
        })
        .await;
        assert_eq!(ui.get_comp_items().row_data(0).unwrap(), "SELECT");
        ui.invoke_comp_picked(0);
        assert_eq!(ui.get_editor_text(), "SELECT");
        // импорт CSV: заголовки автосопоставляются, пустое -> NULL, одна транзакция
        let csv = dir_path.join("in.csv");
        std::fs::write(&csv, "\u{feff}name;qty;лишняя\nимпорт1;100;x\nимпорт2;;y\n\"a;b\";7;z\n").unwrap();
        ui.invoke_import_csv();
        assert!(ui.get_csv_open());
        ui.set_csv_path(csv.to_string_lossy().to_string().into());
        ui.invoke_csv_path_edited(ui.get_csv_path());
        assert_eq!(ui.get_csv_mapping().row_count(), 3);
        assert_eq!(ui.get_csv_mapping().row_data(0).unwrap().target, 2, "name -> колонка #2 (после «пропустить» и id)");
        assert_eq!(ui.get_csv_mapping().row_data(2).unwrap().target, 0);
        assert!(ui.get_csv_ok_enabled());
        ui.invoke_csv_accept();
        wait("импорт", || !ui.get_csv_open() && !ui.get_panel_busy() && ui.get_rows().row_count() == 31).await;
        let r = sql("SELECT name, qty::text FROM public.ui_items WHERE name IN ('импорт1','импорт2','a;b') ORDER BY name");
        assert_eq!(r.len(), 3);
        assert_eq!(r[1], vec!["импорт1", "100"]);
        assert_eq!(r[2], vec!["импорт2", "NULL"], "пустое значение -> NULL");
        // закрытие вкладки
        ui.invoke_tab_close(0);
        assert!(!ui.get_has_tabs());
        slint::quit_event_loop().unwrap();
    })
    .unwrap();
    let f2 = failed.clone();
    slint::Timer::single_shot(Duration::from_secs(90), move || {
        *f2.borrow_mut() = Some("общий таймаут".into());
        let _ = slint::quit_event_loop();
    });
    slint::run_event_loop().unwrap();
    assert!(failed.borrow().is_none(), "{:?}", failed.borrow());
}
