//! data_panel.py + data_grid.py: логика вкладки таблицы.

use std::rc::Rc;

use slint::{ModelRc, SharedString, VecModel};

use crate::app::*;
use crate::consts::*;
use crate::csv_io;
use crate::db::Conn;
use crate::format::{fmt, py_dumps_indent, qtable};
use crate::sql::*;
use crate::value::{CellValue, CellValueExt};

impl App {
    // ---------- вспомогательное ----------

    pub fn active_id(&self) -> Option<u64> {
        let s = self.st.borrow();
        s.active.and_then(|i| s.tabs.get(i)).map(|t| t.id)
    }

    pub fn with_tab<R>(&self, id: u64, f: impl FnOnce(&mut Tab) -> R) -> Option<R> {
        let mut s = self.st.borrow_mut();
        s.tabs.iter_mut().find(|t| t.id == id).map(f)
    }

    pub fn is_active(&self, id: u64) -> bool {
        self.active_id() == Some(id)
    }

    fn tab_grid(&self, id: u64) -> Option<Rc<crate::grid::GridModel>> {
        self.with_tab(id, |t| t.grid.clone())
    }

    /// `page_size`: None для «Все»/«Последние 20».
    fn page_size(size_idx: usize) -> Option<i64> {
        PAGE_SIZES.get(size_idx).and_then(|s| s.parse::<i64>().ok())
    }
    fn is_last20(size_idx: usize) -> bool {
        size_idx == PAGE_SIZES.len()
    }

    // ---------- отрисовка активной вкладки ----------

    pub fn render_panel(&self) {
        let ui = self.ui();
        let s = self.st.borrow();
        let Some(t) = s.active.and_then(|i| s.tabs.get(i)) else {
            ui.set_has_tabs(false);
            return;
        };
        ui.set_has_tabs(true);
        ui.set_heads(t.grid.heads_model());
        ui.set_rows(t.grid.rows_model());
        ui.set_total_w(t.grid.total_width());
        ui.set_filter_text(t.filter_edit.clone().into());
        ui.set_search_text(t.search_edit.clone().into());
        ui.set_search_cols(ModelRc::new(VecModel::from(
            t.search_cols
                .iter()
                .cloned()
                .map(SharedString::from)
                .collect::<Vec<_>>(),
        )));
        ui.set_search_col_index(t.search_col_idx as i32);
        ui.set_lbl_search(t.lbl_search.clone().into());
        ui.set_lbl_search_err(t.lbl_search_err);
        ui.set_quick_checked(t.quick == Some(Quick::Empty));
        ui.set_size_index(t.size_idx as i32);
        ui.set_lbl_page(t.lbl_page.clone().into());
        ui.set_lbl_total(t.lbl_total.clone().into());
        ui.set_prev_enabled(t.prev_en);
        ui.set_next_enabled(t.next_en);
        ui.set_panel_busy(t.busy);
        let has_pk = t.meta.as_ref().is_some_and(|m| !m.pk.is_empty());
        let dirty = t.grid.dirty();
        ui.set_save_enabled(dirty && has_pk);
        ui.set_cancel_enabled(dirty);
        let ro = t.meta.is_some() && !has_pk;
        ui.set_import_enabled(!ro);
        ui.set_delete_enabled(!ro);
        let st = t.grid.state.borrow();
        ui.set_cur_row(st.cur.map(|c| c.0 as i32).unwrap_or(-1));
        ui.set_cur_col(st.cur.map(|c| c.1 as i32).unwrap_or(-1));
    }

    /// `_on_dirty`: доступность «Сохранить»/«Отменить».
    pub fn render_dirty(&self, id: u64) {
        if !self.is_active(id) {
            return;
        }
        let (dirty, has_pk) = {
            let s = self.st.borrow();
            let t = s.tabs.iter().find(|t| t.id == id).unwrap();
            (
                t.grid.dirty(),
                t.meta.as_ref().is_some_and(|m| !m.pk.is_empty()),
            )
        };
        let ui = self.ui();
        ui.set_save_enabled(dirty && has_pk);
        ui.set_cancel_enabled(dirty);
    }

    fn render_cursor(&self, id: u64) {
        if !self.is_active(id) {
            return;
        }
        if let Some(g) = self.tab_grid(id) {
            let st = g.state.borrow();
            let ui = self.ui();
            ui.set_cur_row(st.cur.map(|c| c.0 as i32).unwrap_or(-1));
            ui.set_cur_col(st.cur.map(|c| c.1 as i32).unwrap_or(-1));
        }
    }

    pub fn set_tab_busy(&self, id: u64, on: bool) {
        self.with_tab(id, |t| t.busy = on);
        if self.is_active(id) {
            self.ui().set_panel_busy(on);
        }
    }

    // ---------- загрузка ----------

    /// `open()`.
    pub fn open_load(self: &Rc<Self>, id: u64) {
        let (req, db, seq) = {
            let mut s = self.st.borrow_mut();
            let Some(t) = s.tabs.iter_mut().find(|t| t.id == id) else {
                return;
            };
            let last20 = Self::is_last20(t.size_idx);
            let (limit, offset, order) = if last20 {
                (Some(20), 0, PageOrder::LastByPk)
            } else {
                let ps = Self::page_size(t.size_idx);
                (
                    ps,
                    ps.map(|p| (t.page - 1) * p).unwrap_or(0),
                    t.order
                        .clone()
                        .map(PageOrder::By)
                        .unwrap_or(PageOrder::None),
                )
            };
            t.seq += 1;
            (
                PageRequest {
                    schema: t.schema.clone(),
                    table: t.table.clone(),
                    limit,
                    offset,
                    order,
                    filter_text: t.filter_text.clone(),
                    search_text: t.search_text.clone(),
                    search_col: t.search_column.clone(),
                    quick: t.quick,
                },
                t.database.clone(),
                t.seq,
            )
        };
        self.set_tab_busy(id, true);
        let h = self.spawn(
            Some(db),
            move |c: &Conn| load_page(c, &req),
            move |app, res| app.on_loaded(id, seq, res),
        );
        self.with_tab(id, |t| {
            t.cur_job = Some(h.clone());
            t.jobs.retain(|j| j.is_running());
            t.jobs.push(h);
        });
    }

    fn on_loaded(self: &Rc<Self>, id: u64, seq: u64, res: Result<Page, String>) {
        // устаревший ответ (вкладка закрыта/запрос перезапущен) — игнор (R1)
        match self.with_tab(id, |t| t.seq == seq) {
            Some(true) => {}
            _ => return,
        }
        self.set_tab_busy(id, false);
        match res {
            Err(m) => {
                let table = self.with_tab(id, |t| {
                    t.grid.clear();
                    t.table.clone()
                });
                self.update_pagination(id);
                self.finish_render(id);
                self.notify(
                    &format!("Не удалось загрузить {}: {m}", table.unwrap_or_default()),
                    ERROR,
                );
            }
            Ok(mut page) => {
                self.with_tab(id, |t| {
                    let readonly = page.meta.pk.is_empty();
                    if Self::is_last20(t.size_idx) {
                        page.rows.reverse();
                    }
                    t.grid.set_model(
                        page.meta.columns.clone(),
                        page.meta.pk.clone(),
                        page.rows,
                        readonly,
                    );
                    t.total = page.count;
                    t.truncated = page.truncated;
                    // колонки поиска: «Все колонки» + имена, выбор сохраняется по имени
                    let names: Vec<String> =
                        page.meta.columns.iter().map(|c| c.name.clone()).collect();
                    let current = t.search_cols.get(t.search_col_idx).cloned();
                    let mut cols = vec!["Все колонки".to_string()];
                    cols.extend(names.iter().cloned());
                    match current {
                        Some(c) if c != "Все колонки" && names.contains(&c) => {
                            t.search_col_idx = cols.iter().position(|x| *x == c).unwrap();
                        }
                        _ => {
                            t.search_col_idx = 0;
                            t.search_column = None;
                        }
                    }
                    t.search_cols = cols;
                    t.meta = Some(page.meta);
                });
                self.update_pagination(id);
                self.update_search_label(id, page.count);
                self.finish_render(id);
            }
        }
    }

    /// Подгонка ширин под вьюпорт и обновление UI активной вкладки.
    fn finish_render(&self, id: u64) {
        if self.is_active(id) {
            let w = self.ui().get_grid_view_w();
            if let Some(g) = self.tab_grid(id) {
                if w > 0.0 {
                    g.fit(w);
                }
            }
            self.render_panel();
        }
    }

    pub fn grid_viewport(&self, w: f32) {
        if let Some(id) = self.active_id() {
            if let Some(g) = self.tab_grid(id) {
                g.fit(w);
                self.ui().set_total_w(g.total_width());
            }
        }
    }

    fn update_search_label(&self, id: u64, count: i64) {
        self.with_tab(id, |t| {
            if t.search_text.is_empty() {
                t.lbl_search = String::new();
                t.lbl_search_err = false;
            } else if count > 0 {
                t.lbl_search = format!("найдено {count}");
                t.lbl_search_err = false;
            } else {
                t.lbl_search = format!("«{}» не найдено во всей таблице", t.search_text);
                t.lbl_search_err = true;
            }
        });
    }

    /// `_update_pagination`.
    pub fn update_pagination(&self, id: u64) {
        self.with_tab(id, |t| {
            if Self::is_last20(t.size_idx) {
                t.lbl_page = "Последние 20 строк".into();
                t.prev_en = false;
                t.next_en = false;
                t.lbl_total = format!("Показаны последние 20 строк ({} всего)", t.total);
                return;
            }
            match Self::page_size(t.size_idx) {
                Some(ps) => {
                    let pages = if t.total > 0 {
                        ((t.total + ps - 1) / ps).max(1)
                    } else {
                        1
                    };
                    t.lbl_page = format!("Стр. {} / {}", t.page, pages);
                    t.prev_en = t.page > 1;
                    t.next_en = t.page < pages;
                }
                None => {
                    t.lbl_page = if t.truncated {
                        format!("Первые {} строк из ~{}", MAX_TABLE_ROWS, t.total)
                    } else {
                        "Все строки".into()
                    };
                    t.prev_en = false;
                    t.next_en = false;
                }
            }
            t.lbl_total = if t.truncated {
                format!(
                    "Показаны первые {} из ~{}: остальное — через экспорт CSV/JSON",
                    MAX_TABLE_ROWS, t.total
                )
            } else if !t.filter_text.is_empty() || t.quick.is_some() {
                format!("Найдено строк: {}", t.total)
            } else if t.meta.is_some() {
                format!("Строк (оценка): {}", t.total)
            } else {
                String::new()
            };
        });
    }

    /// `reload()`: отмена текущей загрузки, очистка, повторное открытие.
    pub fn reload(self: &Rc<Self>, id: u64) {
        self.with_tab(id, |t| {
            if let Some(j) = &t.cur_job {
                if j.is_running() {
                    j.cancel();
                }
            }
            t.grid.clear();
        });
        self.open_load(id);
        self.render_dirty(id);
    }

    // ---------- guard правок ----------

    /// `_confirm_discard`: без правок — сразу `then`, иначе спрашиваем.
    pub fn confirm_discard(self: &Rc<Self>, id: u64, then: impl FnOnce(&Rc<App>) + 'static) {
        let dirty = self.with_tab(id, |t| t.grid.dirty()).unwrap_or(false);
        if !dirty {
            then(self);
            return;
        }
        self.ask_confirm(
            "Несохранённые правки",
            "В таблице есть несохранённые изменения. Продолжить без сохранения?",
            "Продолжить",
            true,
            then,
        );
    }

    // ---------- фильтр / поиск / сортировка / страницы ----------

    pub fn filter_edited(&self, text: String) {
        if let Some(id) = self.active_id() {
            self.with_tab(id, |t| t.filter_edit = text);
        }
    }

    pub fn apply_filter(self: &Rc<Self>) {
        let Some(id) = self.active_id() else { return };
        let (text, same, cols) = self
            .with_tab(id, |t| {
                let text = t.filter_edit.trim().to_string();
                (
                    text.clone(),
                    text == t.filter_text,
                    t.meta.as_ref().map(|m| m.columns.clone()),
                )
            })
            .unwrap();
        if same {
            self.reload(id);
            return;
        }
        if !text.is_empty() {
            if let Some(cols) = cols {
                if let Err(e) = build_where(&text, &cols) {
                    self.notify(&e, WARNING);
                    return;
                }
            }
        }
        self.confirm_discard(id, move |app| {
            app.with_tab(id, |t| {
                t.filter_text = text;
                t.page = 1;
            });
            app.reload(id);
        });
    }

    pub fn reset_filter(self: &Rc<Self>) {
        let Some(id) = self.active_id() else { return };
        let dirty_state = self
            .with_tab(id, |t| {
                !t.filter_text.is_empty() || !t.filter_edit.is_empty() || t.quick.is_some()
            })
            .unwrap();
        let go = move |app: &Rc<App>| {
            app.with_tab(id, |t| {
                t.filter_edit.clear();
                t.filter_text.clear();
                t.quick = None; // «Сброс» снимает и быстрый фильтр
                t.page = 1;
            });
            app.render_panel();
            app.reload(id);
        };
        if dirty_state {
            self.confirm_discard(id, go);
        } else {
            go(self);
        }
    }

    pub fn search_edited(self: &Rc<Self>, text: String) {
        let Some(id) = self.active_id() else { return };
        self.with_tab(id, |t| t.search_edit = text);
        self.st.borrow_mut().search_timer_tab = Some(id);
        let aid = self.id;
        self.search_timer.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_millis(SEARCH_DEBOUNCE_MS),
            move || {
                if let Some(a) = app_by_id(aid) {
                    let tab = a.st.borrow().search_timer_tab;
                    if let Some(id) = tab {
                        a.apply_search(id);
                    }
                }
            },
        );
    }

    pub fn search_accepted(self: &Rc<Self>) {
        if let Some(id) = self.active_id() {
            self.apply_search(id);
        }
    }

    pub fn search_col_selected(self: &Rc<Self>, idx: i32) {
        let Some(id) = self.active_id() else { return };
        self.with_tab(id, |t| t.search_col_idx = idx.max(0) as usize);
        self.apply_search(id);
    }

    /// `_apply_search`: сервер ищет по всей таблице; страница 1.
    pub fn apply_search(self: &Rc<Self>, id: u64) {
        self.search_timer.stop();
        let Some((text, column, same)) = self.with_tab(id, |t| {
            let text = t.search_edit.trim().to_string();
            let column = match t.search_col_idx {
                0 => None,
                i => t.search_cols.get(i).cloned(),
            };
            let same = text == t.search_text && column == t.search_column;
            (text, column, same)
        }) else {
            return;
        };
        if same {
            return;
        }
        self.confirm_discard(id, move |app| {
            app.with_tab(id, |t| {
                t.search_text = text;
                t.search_column = column;
                t.page = 1;
            });
            app.reload(id);
        });
    }

    pub fn reset_search(self: &Rc<Self>) {
        let Some(id) = self.active_id() else { return };
        self.confirm_discard(id, move |app| {
            app.with_tab(id, |t| {
                t.search_edit.clear();
                t.search_col_idx = 0;
                t.search_text.clear();
                t.search_column = None;
                t.page = 1;
            });
            app.render_panel();
            app.reload(id);
        });
    }

    pub fn quick_toggled(self: &Rc<Self>, checked: bool) {
        let Some(id) = self.active_id() else { return };
        self.confirm_discard(id, move |app| {
            app.with_tab(id, |t| {
                t.quick = if checked { Some(Quick::Empty) } else { None };
                t.page = 1;
            });
            app.reload(id);
        });
    }

    pub fn header_clicked(self: &Rc<Self>, section: i32) {
        let Some(id) = self.active_id() else { return };
        let Some(name) = self
            .with_tab(id, |t| {
                t.meta
                    .as_ref()
                    .and_then(|m| m.columns.get(section as usize))
                    .map(|c| c.name.clone())
            })
            .flatten()
        else {
            return;
        };
        self.confirm_discard(id, move |app| {
            let sort = app
                .with_tab(id, |t| {
                    // цикл: нет -> ASC -> DESC -> нет
                    let new = match &t.order {
                        Some(o) if o.column == name => {
                            if o.desc {
                                None
                            } else {
                                Some(Order {
                                    column: name.clone(),
                                    desc: true,
                                })
                            }
                        }
                        _ => Some(Order {
                            column: name.clone(),
                            desc: false,
                        }),
                    };
                    t.order = new.clone();
                    new.map(|o| (section as usize, o.desc))
                })
                .flatten();
            if let Some(g) = app.tab_grid(id) {
                g.set_sort(sort);
            }
            app.reload(id);
        });
    }

    pub fn go_page(self: &Rc<Self>, delta: i64) {
        let Some(id) = self.active_id() else { return };
        self.confirm_discard(id, move |app| {
            app.with_tab(id, |t| match Self::page_size(t.size_idx) {
                Some(ps) => {
                    let pages = ((t.total + ps - 1) / ps).max(1);
                    t.page = (t.page + delta).clamp(1, pages);
                }
                None => t.page = 1,
            });
            app.reload(id);
        });
    }

    pub fn size_selected(self: &Rc<Self>, idx: i32) {
        let Some(id) = self.active_id() else { return };
        let idx = idx.max(0) as usize;
        self.confirm_discard(id, move |app| {
            app.with_tab(id, |t| {
                t.size_idx = idx;
                t.page = 1;
            });
            app.reload(id);
        });
        // при отказе контрол вернётся через render_panel (confirm_result)
        let _ = idx;
    }

    // ---------- грид: выделение / правка ----------

    pub fn cell_pressed(&self, which_console: bool, r: i32, c: i32, ctrl: bool, shift: bool) {
        let (grid, id) = if which_console {
            (self.console_grid.clone(), None)
        } else {
            let Some(id) = self.active_id() else { return };
            (self.tab_grid(id).unwrap(), Some(id))
        };
        let (r, c) = (r.max(0) as usize, c.max(0) as usize);
        // Повторный клик по уже текущей ячейке (без модификаторов) —
        // открыть: редактируемая — редактор, иначе просмотр. Определяем ДО
        // press, состояние предыдущего клика живёт в Rust, а не в
        // пересоздаваемых делегатах ListView.
        let repeat = {
            let st = grid.state.borrow();
            !ctrl && !shift && st.selected.contains(&r) && st.cur == Some((r, c))
        };
        {
            let mut st = grid.state.borrow_mut();
            st.press(r, c, ctrl, shift);
        }
        grid.changed_all();
        let ui = self.ui();
        {
            let st = grid.state.borrow();
            if which_console {
                ui.set_res_cur_row(st.cur.map(|c| c.0 as i32).unwrap_or(-1));
                ui.set_res_cur_col(st.cur.map(|c| c.1 as i32).unwrap_or(-1));
            }
        }
        if let Some(id) = id {
            self.render_cursor(id);
        }
        drop(ui);
        if repeat {
            self.open_cell(which_console, r, c);
        }
    }

    /// Протяжка с зажатой ЛКМ: расширить выделение от якорной строки.
    pub fn cell_dragged(&self, which_console: bool, r: i32, c: i32) {
        let Some(grid) = self.grid_for(which_console) else {
            return;
        };
        let (r, c) = (r.max(0) as usize, c.max(0) as usize);
        {
            let mut st = grid.state.borrow_mut();
            st.drag_to(r, c);
        }
        grid.changed_all();
        if let Some(id) = self.active_id() {
            self.render_cursor(id);
        }
    }

    /// Открыть ячейку: редактируемая — редактор (длинное значение — в
    /// диалоге-окне, короткое — инлайн), иначе диалог просмотра.
    fn open_cell(&self, which_console: bool, r: usize, c: usize) {
        let Some(grid) = self.grid_for(which_console) else {
            return;
        };
        if grid.state.borrow().editable(c) {
            self.open_editor(which_console, r, c);
        } else {
            self.show_cell_dialog(which_console, r, c);
        }
    }

    /// Редактор ячейки: много данных (перевод строки или >40 символов) —
    /// всплывающее окно, прижатое к ячейке, иначе инлайн-редактирование.
    fn open_editor(&self, which_console: bool, r: usize, c: usize) {
        if needs_popup(self.grid_for(which_console).as_deref(), r, c) {
            self.show_edit_popup(which_console, r, c);
        } else {
            let ui = self.ui();
            ui.set_edit_req_r(r as i32);
            ui.set_edit_req_c(c as i32);
            ui.set_edit_req_seq(ui.get_edit_req_seq() + 1);
        }
    }

    /// Двойной клик / F2 / Enter: `true` — открыть инлайн-редактор,
    /// `false` — хост сам обработал (диалог просмотра или окно редактора).
    pub fn cell_double(self: &Rc<Self>, which_console: bool, r: i32, c: i32) -> bool {
        let grid = self.grid_for(which_console);
        let Some(grid) = grid else { return false };
        let (r, c) = (r.max(0) as usize, c.max(0) as usize);
        let editable = grid.state.borrow().editable(c);
        if !editable {
            self.show_cell_dialog(which_console, r, c);
            return false;
        }
        if needs_popup(Some(&grid), r, c) {
            self.show_edit_popup(which_console, r, c);
            return false;
        }
        true
    }

    fn grid_for(&self, console: bool) -> Option<Rc<crate::grid::GridModel>> {
        if console {
            Some(self.console_grid.clone())
        } else {
            self.active_id().and_then(|id| self.tab_grid(id))
        }
    }

    pub fn edit_text_for(&self, which_console: bool, r: i32, c: i32) -> String {
        self.grid_for(which_console)
            .map(|g| {
                g.state
                    .borrow()
                    .cell_text(r.max(0) as usize, c.max(0) as usize)
            })
            .unwrap_or_default()
    }

    pub fn cell_commit(&self, r: i32, c: i32, text: String) {
        let Some(id) = self.active_id() else { return };
        let Some(g) = self.tab_grid(id) else { return };
        let (r, c) = (r.max(0) as usize, c.max(0) as usize);
        g.state.borrow_mut().apply_edit(r, c, &text);
        g.changed_row(r);
        self.render_dirty(id);
    }

    pub fn key_nav(&self, d: i32) {
        let Some(id) = self.active_id() else { return };
        let Some(g) = self.tab_grid(id) else { return };
        {
            let mut st = g.state.borrow_mut();
            let n = st.rows.len() as i32;
            if n == 0 {
                return;
            }
            let (r, c) = st.cur.map(|(r, c)| (r as i32, c)).unwrap_or((-1, 0));
            let nr = (r + d).clamp(0, n - 1) as usize;
            st.press(nr, c, false, false);
        }
        g.changed_all();
        self.render_cursor(id);
    }

    pub fn show_cell_dialog(&self, console: bool, r: usize, c: usize) {
        let Some(g) = self.grid_for(console) else {
            return;
        };
        let st = g.state.borrow();
        if r >= st.rows.len() || c >= st.columns.len() {
            return;
        }
        let name = st.columns[c].name.clone();
        let mut text = st.cell_text(r, c);
        if let CellValue::Json(j) = &st.rows[r][c] {
            if !st.edits.contains_key(&(r, c)) {
                text = py_dumps_indent(j, 2);
            }
        }
        let title = match &st.source {
            Some((s, t)) if !console => format!("{} · строка {} · {}", qtable(s, t), r + 1, name),
            _ => format!("строка {} · {}", r + 1, name),
        };
        drop(st);
        self.st.borrow_mut().cell_text = text.clone();
        let ui = self.ui();
        ui.set_cell_title(title.into());
        ui.set_cell_text(text.into());
        ui.set_cell_open(true);
    }

    /// Всплывающее окно редактирования: прижато к ячейке, размер карты —
    /// по объёму текста, многострочный ввод с переносом слов. Сохранение —
    /// Ctrl+Enter, клик мимо окна или потеря фокуса; Esc — отмена.
    pub fn show_edit_popup(&self, console: bool, r: usize, c: usize) {
        let Some(g) = self.grid_for(console) else {
            return;
        };
        let st = g.state.borrow();
        if r >= st.rows.len() || c >= st.columns.len() || c >= st.widths.len() {
            return;
        }
        let mut text = st.cell_text(r, c);
        if let CellValue::Json(j) = &st.rows[r][c] {
            if !st.edits.contains_key(&(r, c)) {
                text = py_dumps_indent(j, 2);
            }
        }
        // позиция ячейки без учёта прокрутки: сумма ширин колонок слева,
        // по вертикали — заголовок 28px + строки по 26px (grid.slint)
        let x: f32 = st.widths.iter().take(c).sum();
        let y = 28.0 + r as f32 * 26.0;
        drop(st);
        let (w, h) = edit_dialog_size(&text);
        let ui = self.ui();
        ui.set_edit_value(text.into());
        ui.set_edit_x(x);
        ui.set_edit_y(y);
        ui.set_edit_w(w);
        ui.set_edit_h(h);
        ui.set_edit_open(true);
    }

    /// Применить правку из всплывающего окна: та же ветка, что инлайн-коммит.
    pub fn edit_dialog_apply(&self, text: String) {
        let Some(id) = self.active_id() else { return };
        let Some(g) = self.tab_grid(id) else { return };
        let (r, c) = {
            let s = g.state.borrow();
            s.cur.unwrap_or((0, 0))
        };
        g.state.borrow_mut().apply_edit(r, c, &text);
        g.changed_row(r);
        self.render_dirty(id);
        let ui = self.ui();
        ui.set_edit_open(false);
    }

    pub fn cell_copy(&self) {
        let t = self.st.borrow().cell_text.clone();
        self.clipboard(&t);
        self.notify("Скопировано", SUCCESS);
    }

    pub fn grid_context(self: &Rc<Self>, console: bool, r: i32, c: i32, x: f32, y: f32) {
        let Some(g) = self.grid_for(console) else {
            return;
        };
        let (r, c) = (r.max(0) as usize, c.max(0) as usize);
        {
            let mut st = g.state.borrow_mut();
            // правый клик по невыделенной строке выделяет её
            if !st.selected.contains(&r) {
                st.press(r, c, false, false);
            } else {
                st.cur = Some((r, c));
            }
        }
        g.changed_all();
        let (readonly, has_src) = {
            let st = g.state.borrow();
            (st.readonly, st.source.is_some() && !console)
        };
        let entries = vec![
            Self::menu_entry("Показать содержимое ячейки…", true),
            Self::menu_entry("Копировать ячейку", true),
            Self::menu_entry("Копировать строку", true),
            Self::menu_entry("Установить NULL", !readonly && !console),
            Self::menu_sep(),
            Self::menu_entry("Открыть в консоли как SELECT", has_src),
        ];
        self.show_menu(MenuCtx::Grid { console, r, c }, entries, x, y);
    }

    pub fn grid_menu_picked(self: &Rc<Self>, console: bool, r: usize, c: usize, i: usize) {
        let Some(g) = self.grid_for(console) else {
            return;
        };
        match i {
            0 => self.show_cell_dialog(console, r, c),
            1 => {
                let t = g.state.borrow().cell_text(r, c);
                self.clipboard(&t);
            }
            2 => {
                let t = {
                    let st = g.state.borrow();
                    (0..st.columns.len())
                        .map(|cc| st.cell_text(r, cc))
                        .collect::<Vec<_>>()
                        .join("\t")
                };
                self.clipboard(&t);
            }
            3 => {
                let changed = g.state.borrow_mut().set_null_selected();
                for r in changed {
                    g.changed_row(r);
                }
                if let Some(id) = self.active_id() {
                    self.render_dirty(id);
                }
            }
            5 => {
                let src = g.state.borrow().source.clone();
                if let Some((s, t)) = src {
                    self.open_console_sql(&format!("SELECT * FROM {} LIMIT 200;", qtable(&s, &t)));
                }
            }
            _ => {}
        }
    }

    // ---------- сохранение / отмена / удаление ----------

    pub fn cancel_edits(&self) {
        let Some(id) = self.active_id() else { return };
        let Some(g) = self.tab_grid(id) else { return };
        if g.dirty() {
            g.state.borrow_mut().clear_edits();
            g.changed_all();
            self.render_dirty(id);
        }
    }

    pub fn save_edits(self: &Rc<Self>) {
        let Some(id) = self.active_id() else { return };
        let Some(g) = self.tab_grid(id) else { return };
        let edits = match g.state.borrow().parsed_edits() {
            Ok(e) => e,
            Err(e) => {
                self.notify(&format!("Не удалось сохранить: {e}"), WARNING);
                return;
            }
        };
        if edits.is_empty() {
            self.render_dirty(id);
            return;
        }
        let Some(meta) = self.with_tab(id, |t| t.meta.clone()).flatten() else {
            return;
        };
        let pk_idx: Vec<usize> = meta.pk.iter().filter_map(|p| meta.col_index(p)).collect();
        // группировка по кортежу PK строки (составные ключи поддержаны)
        let mut groups: Vec<RowUpdate> = vec![];
        {
            let st = g.state.borrow();
            for (r, c, v) in edits {
                let key: Vec<Option<String>> =
                    pk_idx.iter().map(|i| st.rows[r][*i].to_param()).collect();
                match groups.iter_mut().find(|u| u.key == key) {
                    Some(u) => u.cells.push((c, v)),
                    None => groups.push(RowUpdate {
                        key,
                        cells: vec![(c, v)],
                    }),
                }
            }
        }
        self.run_write(id, WriteKind::Update(groups));
    }

    pub fn delete_selected(self: &Rc<Self>) {
        let Some(id) = self.active_id() else { return };
        let Some(g) = self.tab_grid(id) else { return };
        let Some(meta) = self.with_tab(id, |t| t.meta.clone()).flatten() else {
            return;
        };
        if meta.pk.is_empty() {
            return;
        }
        let rows: Vec<usize> = g.state.borrow().selected.iter().copied().collect();
        if rows.is_empty() {
            self.notify("Выберите строки для удаления", WARNING);
            return;
        }
        let (schema, table) = self
            .with_tab(id, |t| (t.schema.clone(), t.table.clone()))
            .unwrap();
        let keys: Vec<Vec<Option<String>>> = {
            let st = g.state.borrow();
            rows.iter()
                .map(|r| {
                    meta.pk
                        .iter()
                        .map(|p| st.rows[*r][meta.col_index(p).unwrap()].to_param())
                        .collect()
                })
                .collect()
        };
        let n = rows.len();
        self.ask_confirm(
            "Удаление",
            &format!(
                "Удалить {} строк(и) из {}? Действие необратимо.",
                n,
                qtable(&schema, &table)
            ),
            "Удалить",
            true,
            move |app| app.run_write(id, WriteKind::Delete(keys)),
        );
    }

    /// `_run_write`: UPDATE/DELETE одной транзакцией (U-D9).
    fn run_write(self: &Rc<Self>, id: u64, kind: WriteKind) {
        let Some((schema, table, db, meta)) = self.with_tab(id, |t| {
            if let Some(j) = &t.cur_job {
                if j.is_running() {
                    j.cancel();
                }
            }
            (
                t.schema.clone(),
                t.table.clone(),
                t.database.clone(),
                t.meta.clone(),
            )
        }) else {
            return;
        };
        let Some(meta) = meta else { return };
        let expected = match &kind {
            WriteKind::Update(u) => u.len(),
            WriteKind::Delete(k) => k.len(),
        };
        let (name, verb) = match &kind {
            WriteKind::Update(_) => ("db_update", "Обновлено"),
            WriteKind::Delete(_) => ("db_delete", "Удалено"),
        };
        let target = format!("{db}/{schema}.{table}");
        self.set_tab_busy(id, true);
        let (cols, pk) = (meta.columns.clone(), meta.pk.clone());
        let (s2, t2) = (schema.clone(), table.clone());
        let tgt_ok = target.clone();
        let h = self.spawn(
            Some(db),
            move |c: &Conn| match kind {
                WriteKind::Update(u) => run_updates(c, &s2, &t2, &cols, &pk, &u),
                WriteKind::Delete(k) => run_deletes(c, &s2, &t2, &cols, &pk, &k),
            },
            move |app, res| {
                app.set_tab_busy(id, false);
                match res {
                    Ok(n) => {
                        app.audit(name, tgt_ok, true, format!("{n} строк"));
                        if n as usize != expected {
                            app.notify(
                                &format!("{verb}: {n} из {expected} строк — часть строк изменена снаружи (другой сеанс?)"),
                                WARNING,
                            );
                        } else {
                            app.notify(&format!("{verb}: {n} строк"), SUCCESS);
                        }
                        app.reload(id);
                    }
                    Err(m) => {
                        app.audit(name, tgt_ok, false, m.clone());
                        app.notify(&format!("Ошибка: {m}"), ERROR);
                    }
                }
            },
        );
        self.with_tab(id, |t| {
            t.cur_job = Some(h.clone());
            t.jobs.push(h);
        });
    }

    // ---------- экспорт ----------

    pub fn export(self: &Rc<Self>, fmt_: &'static str) {
        let Some(id) = self.active_id() else { return };
        let Some((meta, schema, table, db, filter, search, scol, quick, order)) = self
            .with_tab(id, |t| {
                t.meta.clone().map(|m| {
                    (
                        m,
                        t.schema.clone(),
                        t.table.clone(),
                        t.database.clone(),
                        t.filter_text.clone(),
                        t.search_text.clone(),
                        t.search_column.clone(),
                        t.quick,
                        t.order.clone(),
                    )
                })
            })
            .flatten()
        else {
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Экспорт")
            .set_file_name(format!("{table}.{fmt_}"))
            .add_filter(fmt_, &[fmt_])
            .save_file()
        else {
            return;
        };
        // состав экспорта = состав страницы; ошибка фильтра больше не
        // выбрасывает условие молча (U-D8)
        let where_ = match combine_where(&filter, &search, scol.as_deref(), quick, &meta.columns) {
            Ok(w) => w,
            Err(e) => {
                self.notify(&format!("Экспорт отменён: {e}"), WARNING);
                return;
            }
        };
        self.set_tab_busy(id, true);
        let cols = meta.columns.clone();
        const EXPORT_LIMIT: i64 = 100_000;
        let h = self.spawn(
            Some(db),
            move |c: &Conn| {
                let sql = sel_query(
                    &schema,
                    &table,
                    &cols,
                    where_.as_deref(),
                    order.as_ref(),
                    Some(EXPORT_LIMIT),
                    None,
                );
                let rows = c.query(&sql)?.rows;
                let names: Vec<String> = cols.iter().map(|c| c.name.clone()).collect();
                csv_io::write_export(&path, fmt_, &names, &rows, true).map_err(crate::db::DbError)
            },
            move |app, res| {
                app.set_tab_busy(id, false);
                match res {
                    Ok(n) => {
                        let note = if n == EXPORT_LIMIT as usize {
                            " (достигнут лимит 100000 строк)"
                        } else {
                            ""
                        };
                        app.notify(&format!("Экспортировано строк: {n}{note}"), SUCCESS)
                    }
                    Err(m) => app.notify(&format!("Экспорт не удался: {m}"), ERROR),
                }
            },
        );
        self.with_tab(id, |t| t.jobs.push(h));
    }
}

pub enum WriteKind {
    Update(Vec<RowUpdate>),
    Delete(Vec<Vec<Option<String>>>),
}

#[allow(dead_code)]
fn _unused(_: &str) -> String {
    fmt(&CellValue::Null)
}

/// Порог «много данных»: длиннее или многострочное — редактор в окне.
pub const EDIT_POPUP_LEN: usize = 40;
/// Ширина символа 12px mono (согласована с grid.slint CHAR_W) и высота строки.
const EDIT_CHAR_W: f32 = 7.4;
const EDIT_LINE_H: f32 = 17.0;

/// Нужен ли всплывающий редактор: длинный или многострочный текст —
/// инлайн-редактор однострочный, переводы строк в нём теряются.
fn needs_popup(grid: Option<&crate::grid::GridModel>, r: usize, c: usize) -> bool {
    let Some(g) = grid else { return false };
    let text = g.state.borrow().cell_text(r, c);
    text.contains('\n') || text.chars().count() > EDIT_POPUP_LEN
}

/// Размер карты окна редактора под объём текста: ширина — по самой длинной
/// строке, высота — по числу строк; обе зажаты в разумные пределы.
pub fn edit_dialog_size(text: &str) -> (f32, f32) {
    let mut max_len = 0usize;
    let mut lines = 0usize;
    for line in text.split('\n') {
        lines += 1;
        max_len = max_len.max(line.chars().count());
    }
    if lines == 0 {
        lines = 1;
    }
    let w = (max_len as f32 * EDIT_CHAR_W + 44.0).clamp(320.0, 720.0);
    let h = (lines as f32 * EDIT_LINE_H + 90.0).clamp(150.0, 540.0);
    (w, h)
}

#[cfg(test)]
mod edit_dialog_tests {
    use super::*;

    #[test]
    fn edit_dialog_size_adapts() {
        // короткий текст — минимальная карта
        let (w, h) = edit_dialog_size("abc");
        assert_eq!((w, h), (320.0, 150.0));
        // длинная строка расширяет ширину до предела
        let long = "x".repeat(200);
        assert_eq!(edit_dialog_size(&long).0, 720.0);
        // много строк растягивают высоту до предела
        let many = "ab\n".repeat(100);
        assert_eq!(edit_dialog_size(&many).1, 540.0);
        // широкий юникод считается по символам, не по байтам
        let uni = "ф".repeat(50);
        let (w, _) = edit_dialog_size(&uni);
        assert!((w - (50.0 * EDIT_CHAR_W + 44.0)).abs() < 0.01, "{}", w);
    }
}
