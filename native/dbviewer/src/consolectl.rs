//! sql_console.py: выдвижная консоль (UI-часть).

use std::rc::Rc;
use std::time::Instant;

use slint::{ModelRc, SharedString, VecModel};

use crate::app::*;
use crate::console::*;
use crate::consts::*;
use crate::csv_io;
use crate::db::Conn;
use crate::sql::{DbCol, SQL_COMPLETION};
use crate::value::{CellValue, CellValueExt};
use crate::{HlLine, HlRun};

pub enum ConsoleRes {
    Ok {
        rowcount: u64,
        secs: f64,
    },
    Rows {
        columns: Vec<String>,
        rows: Vec<Vec<CellValue>>,
        total: usize,
        secs: f64,
    },
}

fn kind_code(h: Hl) -> i32 {
    match h {
        Hl::None => 0,
        Hl::Keyword => 1,
        Hl::Type => 2,
        Hl::Func => 3,
        Hl::Number => 4,
        Hl::Op => 5,
        Hl::Str => 6,
        Hl::Comment => 7,
    }
}

fn char_of_byte(text: &str, byte: usize) -> usize {
    let b = byte.min(text.len());
    let mut b = b;
    while b > 0 && !text.is_char_boundary(b) {
        b -= 1;
    }
    text[..b].chars().count()
}

fn byte_of_char(text: &str, ch: usize) -> usize {
    text.char_indices()
        .nth(ch)
        .map(|(i, _)| i)
        .unwrap_or(text.len())
}

impl App {
    // ---------- редактор ----------

    pub fn update_highlight(&self) {
        let text = self.ui().get_editor_text().to_string();
        let lines: Vec<HlLine> = highlight_lines(&text)
            .into_iter()
            .map(|runs| HlLine {
                runs: ModelRc::new(VecModel::from(
                    runs.into_iter()
                        .map(|r| HlRun {
                            col: r.col as i32,
                            text: r.text.into(),
                            kind: kind_code(r.hl),
                        })
                        .collect::<Vec<_>>(),
                )),
            })
            .collect();
        self.ui().set_hl_lines(ModelRc::new(VecModel::from(lines)));
    }

    /// `set_sql`/подстановка из истории: текст, подсветка, курсор в конец.
    pub fn set_editor(&self, text: &str) {
        let ui = self.ui();
        ui.set_editor_text(text.into());
        self.update_highlight();
        ui.invoke_set_cursor(text.len() as i32);
        self.close_completer();
    }

    pub fn open_console_sql(&self, sql: &str) {
        self.set_editor(sql);
        let ui = self.ui();
        ui.set_console_open(true);
        ui.invoke_focus_editor();
    }

    pub fn editor_edited(&self) {
        self.update_highlight();
        self.close_completer();
    }

    pub fn clear_editor(&self) {
        self.set_editor("");
    }

    /// Клавиши редактора. true — обработано (не передавать TextInput).
    pub fn editor_key(self: &Rc<Self>, k: i32) -> bool {
        let comp_open = self.st.borrow().comp_open;
        match k {
            1 | 2 => {
                if comp_open {
                    let mut s = self.st.borrow_mut();
                    let n = s.comp_items.len();
                    if n > 0 {
                        s.comp_sel = if k == 1 {
                            s.comp_sel.saturating_sub(1)
                        } else {
                            (s.comp_sel + 1).min(n - 1)
                        };
                    }
                    let sel = s.comp_sel as i32;
                    drop(s);
                    self.ui().set_comp_sel(sel);
                    return true;
                }
                let empty = self.ui().get_editor_text().is_empty();
                let r = self.st.borrow_mut().hist.navigate(k == 1, empty);
                match r {
                    Some(Some(t)) => {
                        self.set_editor(&t);
                        true
                    }
                    Some(None) => {
                        self.set_editor("");
                        true
                    }
                    None => false,
                }
            }
            3 => {
                self.execute(None);
                true
            }
            4 => {
                self.complete();
                true
            }
            5 | 6 => {
                let sel = self.st.borrow().comp_sel;
                self.apply_completion(sel);
                true
            }
            7 => {
                self.close_completer();
                true
            }
            _ => false,
        }
    }

    // ---------- комплитер ----------

    pub fn close_completer(&self) {
        let was = {
            let mut s = self.st.borrow_mut();
            std::mem::replace(&mut s.comp_open, false)
        };
        if was {
            self.ui().set_comp_open(false);
        }
    }

    fn cursor_char(&self, text: &str) -> usize {
        char_of_byte(text, self.ui().get_cursor_byte().max(0) as usize)
    }

    pub fn complete(&self) {
        if self.st.borrow().comp.is_empty() {
            return;
        }
        let text = self.ui().get_editor_text().to_string();
        let chars: Vec<char> = text.chars().collect();
        let pos = self.cursor_char(&text).min(chars.len());
        let (start, pos) = word_span(&chars, pos);
        let word: String = chars[start..pos].iter().collect();
        let cands = candidates(&self.st.borrow().comp, &word);
        if cands.is_empty() {
            self.close_completer();
            return;
        }
        {
            let mut s = self.st.borrow_mut();
            s.comp_items = cands.clone();
            s.comp_sel = 0;
            s.comp_open = true;
        }
        let ui = self.ui();
        ui.set_comp_items(ModelRc::new(VecModel::from(
            cands
                .into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>(),
        )));
        ui.set_comp_sel(0);
        ui.set_comp_open(true);
    }

    pub fn apply_completion(&self, i: usize) {
        let item = self.st.borrow().comp_items.get(i).cloned();
        self.close_completer();
        let Some(item) = item else { return };
        let text = self.ui().get_editor_text().to_string();
        let chars: Vec<char> = text.chars().collect();
        let pos = self.cursor_char(&text).min(chars.len());
        let (start, pos) = word_span(&chars, pos);
        let mut out: String = chars[..start].iter().collect();
        out.push_str(&item);
        let tail: String = chars[pos..].iter().collect();
        let cursor = out.len();
        out.push_str(&tail);
        let ui = self.ui();
        ui.set_editor_text(out.clone().into());
        self.update_highlight();
        ui.invoke_set_cursor(cursor as i32);
        let _ = byte_of_char;
    }

    pub fn load_completion_data(self: &Rc<Self>) {
        let (db, gen) = {
            let mut s = self.st.borrow_mut();
            s.completion_gen += 1;
            (s.current_db.clone(), s.completion_gen)
        };
        self.busy_start();
        let h = self.spawn(
            Some(db),
            |c: &Conn| {
                let rows = c.query(SQL_COMPLETION)?.rows;
                Ok(rows
                    .iter()
                    .map(|r| (r[0].as_str(), r[1].as_str(), r[2].as_str()))
                    .collect::<Vec<_>>())
            },
            move |app, res| {
                app.busy_stop();
                // ошибки — молча (как в python), но устаревший ответ отбрасывается
                if app.st.borrow().completion_gen != gen {
                    return;
                }
                if let Ok(rows) = res {
                    app.st.borrow_mut().comp = CompletionData::from_rows(&rows);
                }
            },
        );
        self.st.borrow_mut().jobs.push(h);
    }

    // ---------- выполнение ----------

    fn console_running(&self) -> bool {
        self.st
            .borrow()
            .console_job
            .as_ref()
            .is_some_and(|j| j.is_running())
    }

    pub fn execute(self: &Rc<Self>, sql: Option<String>) {
        if self.console_running() {
            return;
        }
        let sql = match sql {
            Some(s) => s,
            None => {
                self.st.borrow_mut().hist.pos = -1;
                self.ui().get_editor_text().trim().to_string()
            }
        };
        if sql.is_empty() {
            return;
        }
        let (confirm, db) = {
            let s = self.st.borrow();
            (s.confirm_write && is_write(&sql), s.console_db.clone())
        };
        if confirm {
            let text = format!("Запрос изменит данные в базе «{db}»:\n\n{}", preview(&sql));
            self.ask_confirm(
                "Запись в базу данных",
                &text,
                "Выполнить",
                true,
                move |app| app.run_sql(sql),
            );
        } else {
            self.run_sql(sql);
        }
    }

    fn run_sql(self: &Rc<Self>, sql: String) {
        if self.ui().get_editor_text().as_str() != sql {
            self.set_editor(&sql);
        }
        // история пушится ДО выполнения (в т.ч. ошибочные) — особенность [K]
        let changed = self.st.borrow_mut().hist.push(&sql);
        if changed {
            self.settings.save_history(&self.st.borrow().hist.items);
        }
        let (db, ui) = (self.st.borrow().console_db.clone(), self.ui());
        ui.set_running(true);
        let s2 = sql.clone();
        let h = self.spawn(
            Some(db),
            move |c: &Conn| {
                let t0 = Instant::now();
                if multi_statement(&s2) {
                    // несколько команд: simple-протокол, без результатов
                    c.batch_execute(&s2)?;
                    return Ok(ConsoleRes::Ok {
                        rowcount: 0,
                        secs: t0.elapsed().as_secs_f64(),
                    });
                }
                let full = c.query(&s2)?;
                let secs = t0.elapsed().as_secs_f64();
                if full.columns.is_empty() {
                    return Ok(ConsoleRes::Ok {
                        rowcount: full.affected,
                        secs,
                    });
                }
                let total = full.rows.len();
                let mut rows = full.rows;
                rows.truncate(MAX_CONSOLE_ROWS);
                Ok(ConsoleRes::Rows {
                    columns: full.columns,
                    rows,
                    total,
                    secs,
                })
            },
            |app, res| app.on_console_done(res),
        );
        let mut s = self.st.borrow_mut();
        s.console_job = Some(h.clone());
        s.console_jobs.retain(|j| j.is_running());
        s.console_jobs.push(h);
    }

    fn on_console_done(self: &Rc<Self>, res: Result<ConsoleRes, String>) {
        let ui = self.ui();
        ui.set_running(false);
        match res {
            Ok(ConsoleRes::Ok { rowcount, secs }) => {
                self.console_grid.clear();
                {
                    let mut s = self.st.borrow_mut();
                    s.result_cols.clear();
                    s.result_rows.clear();
                }
                ui.set_res_total_w(0.0);
                ui.set_result_text(
                    format!("OK · затронуто строк: {rowcount} · {secs:.2} с").into(),
                );
            }
            Ok(ConsoleRes::Rows {
                columns,
                rows,
                total,
                secs,
            }) => {
                let cols: Vec<DbCol> = columns
                    .iter()
                    .map(|n| DbCol {
                        name: n.clone(),
                        type_: String::new(),
                        nullable: true,
                        default: String::new(),
                        comment: String::new(),
                    })
                    .collect();
                let shown = rows.len();
                self.console_grid
                    .set_model(cols, vec![], rows.clone(), true);
                let w = ui.get_res_view_w();
                if w > 0.0 {
                    self.console_grid.fit(w);
                }
                ui.set_res_total_w(self.console_grid.total_width());
                {
                    let mut s = self.st.borrow_mut();
                    s.result_cols = columns;
                    s.result_rows = rows;
                }
                ui.set_result_text(
                    format!("Строк: {total} (показано {shown}) · {secs:.2} с").into(),
                );
            }
            Err(msg) => {
                ui.set_result_text(format!("Ошибка: {msg}").into());
                self.notify(&msg, ERROR);
            }
        }
    }

    /// Кнопка отмены (U-C1): CancelRequest + немедленный возврат UI.
    pub fn cancel_run(&self) {
        let j = self.st.borrow_mut().console_job.take();
        if let Some(j) = j {
            j.cancel();
        }
        let ui = self.ui();
        ui.set_running(false);
        ui.set_result_text("Запрос отменён".into());
    }

    pub fn res_viewport(&self, w: f32) {
        self.console_grid.fit(w);
        self.ui().set_res_total_w(self.console_grid.total_width());
    }

    pub fn confirm_toggled(&self, on: bool) {
        self.st.borrow_mut().confirm_write = on;
        self.settings.save_confirm_write(on);
    }

    // ---------- история / закладки ----------

    pub fn history_menu(self: &Rc<Self>, x: f32, y: f32) {
        let (labels, items) = {
            let s = self.st.borrow();
            (
                s.hist.menu_labels(),
                s.hist.items.iter().take(30).cloned().collect::<Vec<_>>(),
            )
        };
        let entries = if labels.is_empty() {
            vec![Self::menu_entry("История пуста", false)]
        } else {
            labels.iter().map(|l| Self::menu_entry(l, true)).collect()
        };
        self.show_menu(MenuCtx::History(items), entries, x, y);
    }

    pub fn bookmark_menu(self: &Rc<Self>, x: f32, y: f32) {
        let names: Vec<String> = self
            .st
            .borrow()
            .bookmarks
            .iter()
            .map(|(n, _)| n.clone())
            .collect();
        let mut entries: Vec<_> = names.iter().map(|n| Self::menu_entry(n, true)).collect();
        entries.push(Self::menu_sep());
        entries.push(Self::menu_entry("Сохранить текущий SQL…", true));
        entries.push(Self::menu_entry("Управление закладками…", true));
        self.show_menu(MenuCtx::Bookmarks(names.len()), entries, x, y);
    }

    pub fn console_menu_picked(self: &Rc<Self>, i: usize) {
        let ctx = std::mem::replace(&mut self.st.borrow_mut().menu, MenuCtx::None);
        self.ui().set_menu_open(false);
        match ctx {
            MenuCtx::History(items) => {
                if let Some(sql) = items.get(i) {
                    self.set_editor(sql);
                }
            }
            MenuCtx::Bookmarks(n) => {
                if i < n {
                    let sql = self.st.borrow().bookmarks[i].1.clone();
                    self.set_editor(&sql);
                    self.execute(None); // «заполнить и сразу выполнить»
                } else if i == n + 1 {
                    self.save_bookmark();
                } else if i == n + 2 {
                    self.manage_bookmarks();
                }
            }
            MenuCtx::Table(name) => self.table_menu_picked(name, i),
            MenuCtx::Grid { console, r, c } => self.grid_menu_picked(console, r, c, i),
            MenuCtx::None => {}
        }
    }

    fn save_bookmark(self: &Rc<Self>) {
        let sql = self.ui().get_editor_text().trim().to_string();
        if sql.is_empty() {
            return;
        }
        self.ask_input(
            "Закладка",
            "Имя закладки:",
            move |app, name| {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return;
                }
                {
                    let mut s = app.st.borrow_mut();
                    match s.bookmarks.iter_mut().find(|(n, _)| *n == name) {
                        Some(b) => b.1 = sql, // перезапись одноимённой
                        None => s.bookmarks.push((name.clone(), sql)),
                    }
                }
                app.settings.save_bookmarks(&app.st.borrow().bookmarks);
                app.notify(&format!("Закладка «{name}» сохранена"), SUCCESS);
            },
        );
    }

    fn bookmarks_model(&self) -> ModelRc<SharedString> {
        ModelRc::new(VecModel::from(
            self.st
                .borrow()
                .bookmarks
                .iter()
                .map(|(n, _)| SharedString::from(n.as_str()))
                .collect::<Vec<_>>(),
        ))
    }

    fn manage_bookmarks(&self) {
        let ui = self.ui();
        ui.set_bm_items(self.bookmarks_model());
        ui.set_bm_index(-1);
        ui.set_bm_open(true);
    }

    pub fn bm_delete(self: &Rc<Self>, i: i32) {
        let name = match self.st.borrow().bookmarks.get(i.max(0) as usize) {
            Some((n, _)) => n.clone(),
            None => return,
        };
        let text = format!("Закладка «{name}» будет удалена безвозвратно.");
        self.ask_confirm(
            "Удалить закладку",
            &text,
            "Удалить",
            true,
            move |app| {
                app.st.borrow_mut().bookmarks.retain(|(n, _)| *n != name);
                app.settings.save_bookmarks(&app.st.borrow().bookmarks);
                let ui = app.ui();
                ui.set_bm_items(app.bookmarks_model());
                ui.set_bm_index(-1);
            },
        );
    }

    // ---------- результат ----------

    pub fn res_export(self: &Rc<Self>, fmt_: &'static str) {
        let (cols, rows) = {
            let s = self.st.borrow();
            (s.result_cols.clone(), s.result_rows.clone())
        };
        if rows.is_empty() {
            self.notify("Нет результата для экспорта", WARNING);
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .set_title("Экспорт")
            .set_file_name(format!("query_result.{fmt_}"))
            .add_filter(fmt_, &[fmt_])
            .save_file()
        else {
            return;
        };
        // файл локальный: соединение с БД не нужно (U-P13)
        match csv_io::write_export(&path, fmt_, &cols, &rows, false) {
            Ok(n) => self.notify(&format!("Экспортировано строк: {n}"), SUCCESS),
            Err(m) => self.notify(&m, ERROR),
        }
    }

    pub fn copy_result(&self) {
        let rows = self.st.borrow().result_rows.clone();
        if rows.is_empty() {
            return;
        }
        self.clipboard(&csv_io::tsv(&rows));
        self.notify("Результат скопирован в буфер", SUCCESS);
    }
}
