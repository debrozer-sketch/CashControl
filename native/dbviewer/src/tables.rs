//! tables_panel.py (+ W3/W12: смена базы синхронизирует консоль, ответы
//! загрузок защищены счётчиками поколений).

use std::rc::Rc;
use std::time::Duration;

use slint::{ModelRc, SharedString, VecModel};

use crate::app::*;
use crate::consts::*;
use crate::db::{Conn, DbError};
use crate::format::qtable;
use crate::sql::*;
use crate::value::CellValueExt;
use crate::TableItem;

pub fn kind_label(k: &str) -> &str {
    match k {
        "r" => "таблица",
        "p" => "таблица (секц.)",
        "v" => "представление",
        "m" => "мат. представление",
        o => o,
    }
}

fn thousands(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

impl App {
    pub fn set_databases(self: &Rc<Self>, dbs: Vec<String>) {
        let ui = self.ui();
        let idx = {
            let s = self.st.borrow();
            dbs.iter().position(|d| *d == s.tables_db).unwrap_or(0)
        };
        ui.set_dbs(ModelRc::new(VecModel::from(
            dbs.into_iter().map(SharedString::from).collect::<Vec<_>>(),
        )));
        ui.set_db_index(idx as i32);
        self.load_tables();
    }

    /// Смена базы: список таблиц, консоль, комплитер и метка следуют за ней (W3).
    pub fn db_selected(self: &Rc<Self>, db: String) {
        if db.is_empty() {
            return;
        }
        {
            let mut s = self.st.borrow_mut();
            if s.tables_db == db {
                return;
            }
            s.tables_db = db.clone();
            s.current_db = db.clone();
            s.console_db = db.clone();
        }
        self.ui().set_console_status(format!("База: {db}").into());
        self.update_conn_label();
        self.load_tables();
        self.load_completion_data();
    }

    pub fn load_tables(self: &Rc<Self>) {
        let (db, schema, gen) = {
            let mut s = self.st.borrow_mut();
            s.tables_gen += 1;
            (s.tables_db.clone(), s.schema.clone(), s.tables_gen)
        };
        let h = self.spawn(
            Some(db),
            move |c: &Conn| {
                let rows = c.query_full(SQL_TABLES, &[Some(schema)])?.rows;
                Ok(rows
                    .iter()
                    .map(|r| (r[0].as_str(), r[1].as_str()))
                    .collect::<Vec<_>>())
            },
            move |app, res| {
                if app.st.borrow().tables_gen != gen {
                    return; // ответ прежней базы/запроса (W12)
                }
                match res {
                    Ok(items) => {
                        app.st.borrow_mut().tables = items;
                        app.apply_tables_search();
                    }
                    Err(m) => app.notify(&m, ERROR),
                }
            },
        );
        let mut s = self.st.borrow_mut();
        s.tables_jobs.retain(|j| j.is_running());
        s.tables_jobs.push(h);
    }

    /// Список таблиц (только r/p) с заголовком-счётчиком.
    pub fn apply_tables_search(&self) {
        let q = self.ui().get_tables_search().trim().to_lowercase();
        let mut s = self.st.borrow_mut();
        let mut shown: Vec<(String, String)> = s
            .tables
            .iter()
            .filter(|(n, k)| {
                (k == "r" || k == "p") && (q.is_empty() || n.to_lowercase().contains(&q))
            })
            .cloned()
            .collect();
        shown.sort_by(|a, b| a.0.cmp(&b.0));
        let mut items = vec![];
        if shown.is_empty() {
            items.push(TableItem {
                name: "ничего не найдено".into(),
                caption: "".into(),
                header: true,
            });
        } else {
            items.push(TableItem {
                name: format!("Таблицы · {}", shown.len()).into(),
                caption: "".into(),
                header: true,
            });
            for (n, k) in &shown {
                items.push(TableItem {
                    name: n.clone().into(),
                    caption: format!("{}.{} · {}", s.schema, n, kind_label(k)).into(),
                    header: false,
                });
            }
        }
        s.shown = shown;
        drop(s);
        self.tables_model.set_vec(items);
    }

    fn shown_at(&self, i: i32) -> Option<(String, String)> {
        // элемент 0 — заголовок группы
        let s = self.st.borrow();
        if i < 1 {
            return None;
        }
        s.shown.get(i as usize - 1).cloned()
    }

    /// Одиночный клик: мгновенный отклик + отложенная (220 мс) загрузка свойств.
    pub fn table_clicked(self: &Rc<Self>, i: i32) {
        let Some((name, kind)) = self.shown_at(i) else {
            return;
        };
        let schema = self.st.borrow().schema.clone();
        self.st.borrow_mut().info_target = Some((name.clone(), kind.clone()));
        let ui = self.ui();
        ui.set_has_info(true);
        ui.set_info_title(format!("{schema}.{name}").into());
        ui.set_info_kind(kind_label(&kind).into());
        ui.set_info_line1("".into());
        ui.set_info_line2("".into());
        ui.set_info_comment("".into());
        ui.set_info_error("".into());
        ui.set_info_loading(true);
        let id = self.id;
        self.info_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(INFO_DEBOUNCE_MS),
            move || {
                if let Some(a) = app_by_id(id) {
                    a.load_info();
                }
            },
        );
    }

    fn load_info(self: &Rc<Self>) {
        let (target, db, schema, gen) = {
            let mut s = self.st.borrow_mut();
            let Some(t) = s.info_target.clone() else {
                return;
            };
            s.info_gen += 1;
            (t, s.tables_db.clone(), s.schema.clone(), s.info_gen)
        };
        let (name, kind) = target;
        let (n2, s2) = (name.clone(), schema.clone());
        let h = self.spawn(
            Some(db),
            move |c: &Conn| {
                let row = c
                    .query_full(SQL_TABLE_INFO, &[Some(s2.clone()), Some(n2.clone())])?
                    .rows;
                let Some(r) = row.first() else {
                    return Err(DbError(format!("{s2}.{n2} не найдена в pg_class")));
                };
                let (est, size, comment) =
                    (r[0].as_i64().unwrap_or(0), r[1].as_str(), r[2].as_str());
                let ncols = c.query_full(SQL_TABLE_NCOLS, &[Some(s2), Some(n2)])?.rows[0][0]
                    .as_i64()
                    .unwrap_or(0);
                Ok((est, size, ncols, comment))
            },
            move |app, res| {
                if app.st.borrow().info_gen != gen {
                    return; // устаревший ответ
                }
                let ui = app.ui();
                ui.set_info_loading(false);
                ui.set_info_title(format!("{schema}.{name}").into());
                ui.set_info_kind(kind_label(&kind).into());
                match res {
                    Ok((est, size, ncols, comment)) => {
                        let est_s = if est > 0 {
                            thousands(est)
                        } else {
                            "—".into()
                        };
                        ui.set_info_error("".into());
                        ui.set_info_line1(
                            format!("Строк (оценка): {est_s} · Колонок: {ncols}").into(),
                        );
                        ui.set_info_line2(format!("Размер: {size}").into());
                        ui.set_info_comment(comment.into());
                    }
                    Err(m) => {
                        ui.set_info_line1("".into());
                        ui.set_info_line2("".into());
                        ui.set_info_comment("".into());
                        ui.set_info_error(m.into());
                    }
                }
            },
        );
        let mut s = self.st.borrow_mut();
        s.tables_jobs.retain(|j| j.is_running());
        s.tables_jobs.push(h);
    }

    pub fn table_activated(self: &Rc<Self>, i: i32) {
        let Some((name, _)) = self.shown_at(i) else {
            return;
        };
        let (db, schema) = {
            let s = self.st.borrow();
            (s.tables_db.clone(), s.schema.clone())
        };
        self.open_table(&db, &schema, &name);
    }

    pub fn table_context(self: &Rc<Self>, i: i32, x: f32, y: f32) {
        let Some((name, _)) = self.shown_at(i) else {
            return;
        };
        let entries = vec![
            Self::menu_entry("Открыть", true),
            Self::menu_entry("Открыть в консоли (SELECT)", true),
            Self::menu_entry("Обновить список", true),
        ];
        self.show_menu(MenuCtx::Table(name), entries, x, y);
    }

    pub fn table_menu_picked(self: &Rc<Self>, name: String, i: usize) {
        let (db, schema) = {
            let s = self.st.borrow();
            (s.tables_db.clone(), s.schema.clone())
        };
        match i {
            0 => self.open_table(&db, &schema, &name),
            1 => self.open_console_sql(&format!(
                "SELECT * FROM {} LIMIT 200;",
                qtable(&schema, &name)
            )),
            2 => self.load_tables(),
            _ => {}
        }
    }
}
