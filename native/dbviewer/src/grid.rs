//! data_grid.py: модель грида (dirty-трекинг, NULL, выделение, ширины).
//! Грид в Slint — виртуализованный ListView; данные живут здесь, а строки
//! для видимой области строятся лениво (`Model::row_data`).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;

use slint::{Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use crate::format::{editable_kind, fmt, kind, parse_value};
use crate::sql::DbCol;
use crate::value::{CellValue, CellValueExt};
use crate::{CellData, ColHead, GridRow};

pub const MAX_COL_W: f32 = 400.0;
pub const MIN_COL_W: f32 = 60.0;
pub const SAMPLE_ROWS: usize = 200;
/// Оценка ширины символа моноширинного шрифта грида (px).
pub const CHAR_W: f32 = 7.4;
/// Предел длины текста, который реально рисуется в ячейке (полный текст —
/// в диалоге просмотра и буфере).
const DISPLAY_CHARS: usize = 400;

#[derive(Default)]
pub struct GridState {
    pub columns: Vec<DbCol>,
    pub pk: Vec<String>,
    pub rows: Vec<Vec<CellValue>>,
    pub readonly: bool,
    /// правки: (строка, колонка) -> введённый текст
    pub edits: BTreeMap<(usize, usize), String>,
    /// ячейки, переведённые в NULL через меню (отображаются как NULL-стиль)
    pub nulled: HashSet<(usize, usize)>,
    pub selected: BTreeSet<usize>,
    pub anchor: Option<usize>,
    pub cur: Option<(usize, usize)>,
    pub widths: Vec<f32>,
    /// Ширины выставлены вручную (перетаскивание разделителя): автоподгонка
    /// и пересчёт при перезагрузке страницы выключены до смены таблицы.
    pub manual: bool,
    pub source: Option<(String, String)>,
    pub sort: Option<(usize, bool)>, // (колонка, desc)
}

impl GridState {
    pub fn dirty(&self) -> bool {
        !self.edits.is_empty()
    }

    pub fn is_pk_col(&self, c: usize) -> bool {
        self.columns
            .get(c)
            .is_some_and(|col| self.pk.contains(&col.name))
    }

    /// Редактируемость: не readonly, не PK-колонка, kind != other.
    pub fn editable(&self, c: usize) -> bool {
        !self.readonly
            && !self.is_pk_col(c)
            && self
                .columns
                .get(c)
                .is_some_and(|col| editable_kind(kind(&col.type_)))
    }

    pub fn orig_text(&self, r: usize, c: usize) -> String {
        self.rows
            .get(r)
            .and_then(|x| x.get(c))
            .map(fmt)
            .unwrap_or_default()
    }

    pub fn cell_text(&self, r: usize, c: usize) -> String {
        match self.edits.get(&(r, c)) {
            Some(t) => t.clone(),
            None => self.orig_text(r, c),
        }
    }

    pub fn is_null_cell(&self, r: usize, c: usize) -> bool {
        self.nulled.contains(&(r, c))
            || (!self.edits.contains_key(&(r, c))
                && self
                    .rows
                    .get(r)
                    .and_then(|x| x.get(c))
                    .is_some_and(|v| v.is_null()))
    }

    /// `_on_item_changed`: фиксация/снятие правки. true — изменилось dirty-состояние.
    pub fn apply_edit(&mut self, r: usize, c: usize, text: &str) -> bool {
        if self.readonly || !self.editable(c) {
            return false;
        }
        let was = self.dirty();
        self.nulled.remove(&(r, c));
        if text == self.orig_text(r, c) {
            self.edits.remove(&(r, c));
        } else {
            self.edits.insert((r, c), text.to_string());
        }
        was != self.dirty()
    }

    /// «Установить NULL» по выделению: PK/нередактируемые пропускаются,
    /// только если значение ещё не NULL. Возвращает затронутые строки.
    pub fn set_null_selected(&mut self) -> Vec<usize> {
        let mut rows: Vec<usize> = self.selected.iter().copied().collect();
        if rows.is_empty() {
            if let Some((r, _)) = self.cur {
                rows.push(r);
            }
        }
        let cols: Vec<usize> = match self.cur {
            Some((_, c)) => vec![c],
            None => vec![],
        };
        // SelectRows: действие распространяется на всю строку (как диапазон
        // выделения python), т.е. на все редактируемые колонки
        let _ = cols;
        let mut changed = vec![];
        for r in rows {
            for c in 0..self.columns.len() {
                if !self.editable(c) || r >= self.rows.len() {
                    continue;
                }
                if !self.is_null_cell(r, c) {
                    self.edits.insert((r, c), "NULL".into());
                    self.nulled.insert((r, c));
                    if !changed.contains(&r) {
                        changed.push(r);
                    }
                }
            }
        }
        changed
    }

    /// `edits()`: правки -> параметры; ошибка парсинга наружу.
    pub fn parsed_edits(&self) -> Result<Vec<(usize, usize, Option<String>)>, String> {
        let mut out = vec![];
        for ((r, c), text) in &self.edits {
            out.push((*r, *c, parse_value(text, &self.columns[*c].type_)?));
        }
        Ok(out)
    }

    pub fn clear_edits(&mut self) {
        self.edits.clear();
        self.nulled.clear();
    }

    /// Выделение: клик / Ctrl / Shift.
    pub fn press(&mut self, r: usize, c: usize, ctrl: bool, shift: bool) {
        if r >= self.rows.len() {
            return;
        }
        if shift {
            let a = self.anchor.unwrap_or(r);
            let (lo, hi) = (a.min(r), a.max(r));
            if !ctrl {
                self.selected.clear();
            }
            self.selected.extend(lo..=hi);
        } else if ctrl {
            if !self.selected.remove(&r) {
                self.selected.insert(r);
            }
            self.anchor = Some(r);
        } else {
            self.selected.clear();
            self.selected.insert(r);
            self.anchor = Some(r);
        }
        self.cur = Some((r, c));
    }

    /// Протяжка мышью с зажатой ЛКМ: расширить выделение от якорной строки
    /// (как shift-клик). Вызывается только пока TouchArea держит кнопку.
    pub fn drag_to(&mut self, r: usize, c: usize) {
        if r >= self.rows.len() {
            return;
        }
        self.press(r, c, false, true);
    }

    /// `_initial_width`: по заголовку и первым 200 строкам, [60, 400].
    pub fn initial_width(&self, c: usize) -> f32 {
        let hdr = self.columns[c].name.chars().count() as f32 * CHAR_W + 28.0;
        let mut w = hdr;
        for r in 0..self.rows.len().min(SAMPLE_ROWS) {
            let n = self.orig_text(r, c).chars().count() as f32 * CHAR_W;
            w = w.max(n.min(MAX_COL_W - 28.0) + 28.0);
        }
        w.clamp(MIN_COL_W, MAX_COL_W)
    }

    /// Вписать ширины в вьюпорт: и излишек, и нехватку распределить между
    /// колонками, чтобы все колонки были видны без горизонтальной прокрутки.
    /// Ручные ширины (`manual`) не трогаются — их выставил оператор.
    pub fn fit_columns(&mut self, viewport_w: f32) {
        if self.manual {
            return;
        }
        let n = self.widths.len();
        if n == 0 {
            return;
        }
        let target = (viewport_w - 2.0).max(30.0 * n as f32);
        let used: f32 = self.widths.iter().sum();
        if used <= 0.0 {
            return;
        }
        let k = target / used;
        for w in &mut self.widths {
            *w = (*w * k).clamp(30.0, MAX_COL_W);
        }
    }

    pub fn total_width(&self) -> f32 {
        self.widths.iter().sum()
    }
}

fn display(s: &str) -> SharedString {
    let mut out = String::with_capacity(s.len().min(DISPLAY_CHARS * 2));
    for (i, ch) in s.chars().enumerate() {
        if i >= DISPLAY_CHARS {
            break;
        }
        out.push(match ch {
            '\n' | '\r' | '\t' => ' ',
            c => c,
        });
    }
    out.into()
}

/// Модель для ListView + модель заголовков.
pub struct GridModel {
    pub state: RefCell<GridState>,
    notify: ModelNotify,
    pub heads: Rc<VecModel<ColHead>>,
}

impl GridModel {
    pub fn new() -> Rc<Self> {
        Rc::new(GridModel {
            state: RefCell::new(GridState::default()),
            notify: ModelNotify::default(),
            heads: Rc::new(VecModel::default()),
        })
    }

    pub fn rows_model(self: &Rc<Self>) -> ModelRc<GridRow> {
        ModelRc::from(self.clone() as Rc<dyn Model<Data = GridRow>>)
    }

    pub fn heads_model(&self) -> ModelRc<ColHead> {
        ModelRc::from(self.heads.clone())
    }

    /// `set_model`. После вызова надо вызвать `fit(viewport_w)`.
    pub fn set_model(
        &self,
        columns: Vec<DbCol>,
        pk: Vec<String>,
        rows: Vec<Vec<CellValue>>,
        readonly: bool,
    ) {
        {
            let mut s = self.state.borrow_mut();
            let source = s.source.take();
            let sort = s.sort.take();
            // Та же таблица (те же имена колонок) — ширины и ручной режим
            // сохраняются: перезагрузка страницы, сортировка, фильтр не
            // сбрасывают то, что выставил оператор. Смена таблицы —
            // раскладка заново по начальным оценкам.
            let same_table = source.is_some()
                && s.widths.len() == columns.len()
                && s.columns
                    .iter()
                    .map(|c| &c.name)
                    .eq(columns.iter().map(|c| &c.name));
            let carried = same_table.then(|| (std::mem::take(&mut s.widths), s.manual));
            *s = GridState {
                columns,
                pk,
                rows,
                readonly,
                source,
                sort,
                ..Default::default()
            };
            // строки короче набора колонок дополняются NULL (защита P3)
            let n = s.columns.len();
            for r in &mut s.rows {
                r.resize(n, CellValue::Null);
            }
            match carried {
                Some((w, m)) => {
                    s.widths = w;
                    s.manual = m;
                }
                None => s.widths = (0..n).map(|c| s.initial_width(c)).collect(),
            }
        }
        self.rebuild_heads();
        self.notify.reset();
    }

    pub fn clear(&self) {
        {
            let mut s = self.state.borrow_mut();
            let source = s.source.take();
            let sort = s.sort.take();
            *s = GridState {
                source,
                sort,
                ..Default::default()
            };
        }
        self.rebuild_heads();
        self.notify.reset();
    }

    pub fn rebuild_heads(&self) {
        let s = self.state.borrow();
        let v: Vec<ColHead> = s
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| ColHead {
                name: c.name.clone().into(),
                width: s.widths.get(i).copied().unwrap_or(MIN_COL_W),
                sort: match s.sort {
                    Some((sc, desc)) if sc == i => {
                        if desc {
                            2
                        } else {
                            1
                        }
                    }
                    _ => 0,
                },
            })
            .collect();
        self.heads.set_vec(v);
    }

    pub fn fit(&self, viewport_w: f32) {
        self.state.borrow_mut().fit_columns(viewport_w);
        self.rebuild_heads();
    }

    pub fn set_col_width(&self, c: usize, w: f32) {
        {
            let mut s = self.state.borrow_mut();
            if c < s.widths.len() {
                s.widths[c] = w;
                // Ручная раскладка: автоподгонка и пересчёт при перезагрузке
                // этой таблицы больше не трогают ширины.
                s.manual = true;
            }
        }
        if let Some(mut h) = self.heads.row_data(c) {
            h.width = w;
            self.heads.set_row_data(c, h);
        }
    }

    pub fn set_sort(&self, sort: Option<(usize, bool)>) {
        self.state.borrow_mut().sort = sort;
        self.rebuild_heads();
    }

    pub fn total_width(&self) -> f32 {
        self.state.borrow().total_width()
    }

    pub fn changed_row(&self, r: usize) {
        self.notify.row_changed(r);
    }

    pub fn changed_all(&self) {
        self.notify.reset();
    }

    pub fn dirty(&self) -> bool {
        self.state.borrow().dirty()
    }

    pub fn row_count_state(&self) -> usize {
        self.state.borrow().rows.len()
    }
}

impl Model for GridModel {
    type Data = GridRow;

    fn row_count(&self) -> usize {
        self.state.borrow().rows.len()
    }

    fn row_data(&self, r: usize) -> Option<GridRow> {
        let s = self.state.borrow();
        if r >= s.rows.len() {
            return None;
        }
        let cells: Vec<CellData> = (0..s.columns.len())
            .map(|c| CellData {
                text: display(&s.cell_text(r, c)),
                is_null: s.is_null_cell(r, c),
                dirty: s.edits.contains_key(&(r, c)),
                editable: s.editable(c),
            })
            .collect();
        Some(GridRow {
            cells: ModelRc::new(VecModel::from(cells)),
            selected: s.selected.contains(&r),
            alt: r % 2 == 1,
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(n: &str, t: &str) -> DbCol {
        DbCol {
            name: n.into(),
            type_: t.into(),
            nullable: true,
            default: String::new(),
            comment: String::new(),
        }
    }

    fn state() -> GridState {
        let mut s = GridState {
            columns: vec![
                col("id", "integer"),
                col("name", "text"),
                col("tags", "text[]"),
            ],
            pk: vec!["id".into()],
            rows: vec![
                vec![
                    CellValue::Int(1),
                    CellValue::Text("a".into()),
                    CellValue::Null,
                ],
                vec![CellValue::Int(2), CellValue::Null, CellValue::Null],
            ],
            ..Default::default()
        };
        s.widths = vec![80.0, 100.0, 100.0];
        s
    }

    #[test]
    fn editability() {
        let s = state();
        assert!(!s.editable(0)); // PK
        assert!(s.editable(1));
        assert!(!s.editable(2)); // массив
        let mut ro = state();
        ro.readonly = true;
        assert!(!ro.editable(1));
    }

    #[test]
    fn dirty_tracking() {
        let mut s = state();
        assert!(s.apply_edit(0, 1, "b")); // стало dirty
        assert_eq!(s.cell_text(0, 1), "b");
        assert!(!s.apply_edit(0, 1, "c")); // состояние не изменилось
        assert!(s.apply_edit(0, 1, "a")); // вернули исходный текст -> чисто
        assert!(!s.dirty());
        assert!(!s.apply_edit(0, 0, "9")); // PK не правится
        assert!(!s.dirty());
    }

    #[test]
    fn null_menu_and_parse() {
        let mut s = state();
        s.press(0, 1, false, false);
        let ch = s.set_null_selected();
        assert_eq!(ch, vec![0]);
        assert_eq!(s.cell_text(0, 1), "NULL");
        assert!(s.is_null_cell(0, 1));
        // строка 1: name уже NULL -> не трогаем
        s.press(1, 1, false, false);
        assert!(s.set_null_selected().is_empty());
        let e = s.parsed_edits().unwrap();
        assert_eq!(e, vec![(0, 1, None)]);
        s.edits.insert((0, 1), "x".into());
        assert_eq!(s.parsed_edits().unwrap(), vec![(0, 1, Some("x".into()))]);
    }

    #[test]
    fn selection() {
        let mut s = state();
        s.press(0, 0, false, false);
        s.press(1, 0, true, false);
        assert_eq!(s.selected.len(), 2);
        s.press(1, 0, true, false);
        assert_eq!(s.selected.len(), 1);
        s.press(0, 0, false, false);
        s.press(1, 0, false, true);
        assert_eq!(s.selected.iter().copied().collect::<Vec<_>>(), vec![0, 1]);
    }

    #[test]
    fn drag_select() {
        let mut s = state();
        s.press(1, 0, false, false);
        // протяжка вверх и вниз расширяет диапазон от якорной строки
        s.drag_to(0, 1);
        assert_eq!(s.selected.iter().copied().collect::<Vec<_>>(), vec![0, 1]);
        assert_eq!(s.cur, Some((0, 1)));
        s.press(1, 0, false, false);
        s.drag_to(1, 0);
        assert_eq!(s.selected.iter().copied().collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn widths() {
        let mut s = state();
        let w = s.initial_width(1);
        assert!((MIN_COL_W..=MAX_COL_W).contains(&w));
        s.widths = vec![100.0, 100.0, 100.0];
        // вписывание: излишек растягивается на все колонки
        s.fit_columns(500.0);
        assert!((s.total_width() - 498.0).abs() < 3.0, "{}", s.total_width());
        // нехватка сжимается: все колонки остаются видимыми
        s.manual = false;
        s.widths = vec![300.0, 300.0, 300.0];
        s.fit_columns(400.0);
        assert!(s.total_width() <= 400.0, "{}", s.total_width());
        // ручная раскладка автоподгонкой не трогается
        s.manual = true;
        s.fit_columns(100.0);
        assert!((s.total_width() - 398.0).abs() < 1.0, "{}", s.total_width());
    }

    #[test]
    fn set_model_keeps_widths_for_same_table() {
        let m = GridModel::new();
        m.state.borrow_mut().source = Some(("public".into(), "t".into()));
        m.set_model(
            vec![col("id", "integer"), col("name", "text")],
            vec!["id".into()],
            vec![vec![CellValue::Int(1), CellValue::Text("a".into())]],
            false,
        );
        m.set_col_width(1, 250.0);
        assert!(m.state.borrow().manual);
        // та же таблица: ширина и ручной режим переживают перезагрузку
        m.set_model(
            vec![col("id", "integer"), col("name", "text")],
            vec!["id".into()],
            vec![vec![CellValue::Int(2), CellValue::Text("b".into())]],
            false,
        );
        {
            let s = m.state.borrow();
            assert_eq!(s.widths[1], 250.0);
            assert!(s.manual);
        }
        // другая таблица: раскладка заново, ручной режим снят
        m.set_model(
            vec![col("x", "integer"), col("y", "text")],
            vec![],
            vec![],
            true,
        );
        let s = m.state.borrow();
        assert!(!s.manual);
        assert_ne!(s.widths[1], 250.0);
    }
}
