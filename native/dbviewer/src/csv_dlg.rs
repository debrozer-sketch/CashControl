//! csv_import.py + data_panel.import_csv: диалог и импорт.

use std::path::PathBuf;
use std::rc::Rc;

use slint::{ModelRc, SharedString, VecModel};

use crate::app::*;
use crate::csv_io::*;
use crate::db::{Conn, DbError};
use crate::format::qi;
use crate::sql::{insert_batch, INSERT_BATCH_ROWS};
use crate::{MapRow, PrevRow};

impl App {
    /// `import_csv`: гард на мету и PK, затем подтверждение потери правок.
    pub fn import_csv(self: &Rc<Self>) {
        let Some(id) = self.active_id() else { return };
        let ok = self
            .with_tab(id, |t| t.meta.as_ref().is_some_and(|m| !m.pk.is_empty()))
            .unwrap_or(false);
        if !ok {
            return;
        }
        self.confirm_discard(id, move |app| app.open_csv_dialog(id));
    }

    fn open_csv_dialog(self: &Rc<Self>, id: u64) {
        let Some(names) = self
            .with_tab(id, |t| {
                t.meta
                    .as_ref()
                    .map(|m| m.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>())
            })
            .flatten()
        else {
            return;
        };
        self.st.borrow_mut().csv = Some(CsvDlg {
            tab_id: id,
            rows: vec![],
            ncols: 0,
            mapping: vec![],
        });
        let mut targets = vec!["— пропустить —".to_string()];
        targets.extend(names);
        let ui = self.ui();
        ui.set_csv_targets(ModelRc::new(VecModel::from(
            targets
                .into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>(),
        )));
        ui.set_csv_path("".into());
        ui.set_csv_enc_index(0);
        ui.set_csv_delim_index(0);
        ui.set_csv_header_index(0);
        ui.set_csv_empty_null(true);
        ui.set_csv_error("".into());
        ui.set_csv_ok_enabled(false);
        ui.set_csv_preview(ModelRc::new(VecModel::default()));
        ui.set_csv_mapping(ModelRc::new(VecModel::default()));
        ui.set_csv_open(true);
    }

    pub fn csv_browse(self: &Rc<Self>) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title("CSV файл")
            .add_filter("csv", &["csv"])
            .pick_file()
        {
            self.ui()
                .set_csv_path(p.to_string_lossy().to_string().into());
            self.csv_refresh(true);
        }
    }

    /// `_load_preview`: превью (потоково) + перестройка маппинга.
    /// `rebuild_map` = false сохраняет выбор пользователя (изменилось только
    /// не влияющее на структуру).
    pub fn csv_refresh(self: &Rc<Self>, rebuild_map: bool) {
        let _ = rebuild_map;
        let ui = self.ui();
        let path = ui.get_csv_path().trim().to_string();
        if path.is_empty() {
            return;
        }
        let enc = ENCODINGS[ui.get_csv_enc_index().clamp(0, 2) as usize];
        let delim = DELIMITERS[ui.get_csv_delim_index().clamp(0, 2) as usize];
        let header = ui.get_csv_header_index() == 0;
        let (rows, err) = match read_preview(&PathBuf::from(&path), enc, delim) {
            Ok(r) => (r, String::new()),
            Err(e) => (vec![], format!("Ошибка чтения: {e}")),
        };
        let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        let targets: Vec<String> = {
            let s = self.st.borrow();
            let Some(d) = &s.csv else { return };
            let t = s.tabs.iter().find(|t| t.id == d.tab_id);
            t.and_then(|t| t.meta.as_ref())
                .map(|m| m.columns.iter().map(|c| c.name.clone()).collect())
                .unwrap_or_default()
        };
        let mut mapping = vec![];
        let mut map_rows = vec![];
        for c in 0..ncols {
            let src = if header && rows.first().is_some_and(|r| c < r.len()) {
                rows[0][c].clone()
            } else {
                format!("колонка {}", c + 1)
            };
            // автоподбор только при заголовках (перестраивается при смене — фикс D1)
            let t = if header {
                auto_map(&src, &targets).map(|i| i + 1).unwrap_or(0)
            } else {
                0
            };
            mapping.push(t);
            map_rows.push(MapRow {
                source: src.into(),
                target: t as i32,
            });
        }
        let prev: Vec<PrevRow> = rows
            .iter()
            .map(|r| PrevRow {
                cells: ModelRc::new(VecModel::from(
                    (0..ncols)
                        .map(|c| SharedString::from(r.get(c).map(String::as_str).unwrap_or("")))
                        .collect::<Vec<_>>(),
                )),
            })
            .collect();
        ui.set_csv_preview(ModelRc::new(VecModel::from(prev)));
        ui.set_csv_preview_cols(ncols as i32);
        ui.set_csv_mapping(ModelRc::new(VecModel::from(map_rows)));
        {
            let mut s = self.st.borrow_mut();
            if let Some(d) = &mut s.csv {
                d.rows = rows;
                d.ncols = ncols;
                d.mapping = mapping;
            }
        }
        ui.set_csv_error(err.into());
        self.csv_validate();
    }

    /// Валидация маппинга (D7): кнопка активна только при корректном выборе.
    fn csv_validate(&self) {
        let ui = self.ui();
        let (ncols, map) = {
            let s = self.st.borrow();
            match &s.csv {
                Some(d) => (
                    d.ncols,
                    d.mapping
                        .iter()
                        .map(|t| if *t == 0 { None } else { Some(*t - 1) })
                        .collect::<Vec<_>>(),
                ),
                None => return,
            }
        };
        let has_file = !ui.get_csv_path().trim().is_empty();
        match validate_mapping(ncols, &map) {
            Ok(()) => {
                ui.set_csv_ok_enabled(true);
                if ui.get_csv_error().starts_with("Ошибка чтения") {
                    ui.set_csv_ok_enabled(false);
                } else {
                    ui.set_csv_error("".into());
                }
            }
            Err(e) => {
                ui.set_csv_ok_enabled(false);
                if has_file && !ui.get_csv_error().starts_with("Ошибка чтения") {
                    ui.set_csv_error(e.into());
                }
            }
        }
    }

    pub fn csv_map_selected(&self, row: i32, target: i32) {
        {
            let mut s = self.st.borrow_mut();
            if let Some(d) = &mut s.csv {
                if let Some(m) = d.mapping.get_mut(row.max(0) as usize) {
                    *m = target.max(0) as usize;
                }
            }
        }
        self.csv_validate();
    }

    pub fn csv_cancel(&self) {
        self.st.borrow_mut().csv = None;
        self.ui().set_csv_open(false);
    }

    pub fn csv_accept(self: &Rc<Self>) {
        let ui = self.ui();
        let (path, enc, delim, header, empty_null) = (
            PathBuf::from(ui.get_csv_path().trim()),
            ENCODINGS[ui.get_csv_enc_index().clamp(0, 2) as usize],
            DELIMITERS[ui.get_csv_delim_index().clamp(0, 2) as usize],
            ui.get_csv_header_index() == 0,
            ui.get_csv_empty_null(),
        );
        let Some(dlg) = self.st.borrow_mut().csv.take() else {
            return;
        };
        ui.set_csv_open(false);
        let id = dlg.tab_id;
        let mapped: Vec<(usize, usize)> = dlg
            .mapping
            .iter()
            .enumerate()
            .filter(|(_, t)| **t != 0)
            .map(|(j, t)| (j, *t - 1))
            .collect();
        let Some((meta, schema, table, db)) = self
            .with_tab(id, |t| {
                t.meta
                    .clone()
                    .map(|m| (m, t.schema.clone(), t.table.clone(), t.database.clone()))
            })
            .flatten()
        else {
            return;
        };
        let qtable_ = format!("{}.{}", qi(&schema), qi(&table));
        let cols_sql = mapped
            .iter()
            .map(|(_, t)| qi(&meta.columns[*t].name))
            .collect::<Vec<_>>()
            .join(", ");
        let types: Vec<String> = mapped
            .iter()
            .map(|(_, t)| meta.columns[*t].type_.clone())
            .collect();
        self.set_tab_busy(id, true);
        let h = self.spawn(
            Some(db),
            move |c: &Conn| {
                // одна транзакция на весь импорт (U-D4): либо всё, либо ничего
                c.batch_execute("BEGIN")?;
                let r = (|| -> Result<usize, DbError> {
                    let mut batch: Vec<Vec<Option<String>>> = vec![];
                    let mut inserted = 0usize;
                    let mut flush = |batch: &mut Vec<Vec<Option<String>>>| -> Result<(), DbError> {
                        inserted += insert_batch(c, &qtable_, &cols_sql, batch, &types)?;
                        batch.clear();
                        if c.cancelled() {
                            return Err(DbError("отменено".into()));
                        }
                        Ok(())
                    };
                    let mut err: Option<DbError> = None;
                    let res = for_each_row(&path, enc, delim, |i, line| {
                        if i == 0 && header {
                            return Ok(());
                        }
                        batch.push(
                            mapped
                                .iter()
                                .map(|(j, _)| match line.get(*j) {
                                    None => None,
                                    Some(v) if empty_null && v.trim().is_empty() => None,
                                    Some(v) => Some(v.clone()),
                                })
                                .collect(),
                        );
                        if batch.len() >= INSERT_BATCH_ROWS {
                            if let Err(e) = flush(&mut batch) {
                                err = Some(e);
                                return Err("stop".into());
                            }
                        }
                        Ok(())
                    });
                    if let Some(e) = err {
                        return Err(e);
                    }
                    res.map_err(DbError)?;
                    if !batch.is_empty() {
                        flush(&mut batch)?;
                    }
                    Ok(inserted)
                })();
                match r {
                    Ok(n) => {
                        c.batch_execute("COMMIT")?;
                        Ok(n)
                    }
                    Err(e) => {
                        let _ = c.batch_execute("ROLLBACK");
                        Err(e)
                    }
                }
            },
            move |app, res| {
                app.set_tab_busy(id, false);
                match res {
                    Ok(n) => {
                        app.notify(&format!("Импортировано строк: {n}"), SUCCESS);
                        app.reload(id);
                    }
                    Err(m) => app.notify(&format!("Импорт не удался: {m}"), ERROR),
                }
            },
        );
        self.with_tab(id, |t| t.jobs.push(h));
    }
}
