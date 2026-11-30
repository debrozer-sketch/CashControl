//! Модель рабочих зон: вкладки, выделение по ИМЕНАМ (не по индексам — переживает
//! обновление списка), история, фильтр, быстрый поиск, сравнение панелей.

use std::collections::BTreeSet;

use crate::mask::{filter_match, Mask};
use crate::path;
use crate::vfs::*;

pub const UP: &str = "..";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Ext,
    Size,
    Modified,
}

impl SortKey {
    pub fn as_str(&self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Ext => "ext",
            SortKey::Size => "size",
            SortKey::Modified => "modified",
        }
    }
    pub fn parse(s: &str) -> SortKey {
        match s {
            "ext" => SortKey::Ext,
            "size" => SortKey::Size,
            "modified" => SortKey::Modified,
            _ => SortKey::Name,
        }
    }
}

pub struct TabState {
    pub id: u64,
    pub source: Source,
    /// профиль соединения (для восстановления сессии); None — локальный/демо
    pub profile: Option<String>,
    pub path: String,
    pub raw: Vec<Entry>,
    pub view: Vec<Entry>,
    pub cursor: Option<String>,
    pub selected: BTreeSet<String>,
    pub anchor: Option<String>,
    pub sort: SortKey,
    pub asc: bool,
    pub show_hidden: bool,
    pub filter: String,
    pub back: Vec<String>,
    pub fwd: Vec<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub quick: String,
    /// поколение запроса листинга: ответ устаревшего отбрасывается
    pub gen: u64,
    cursor_idx_hint: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub dirs: usize,
    pub files: usize,
    pub sel_dirs: usize,
    pub sel_files: usize,
    pub sel_bytes: u64,
    pub total_bytes: u64,
}

impl TabState {
    pub fn new(id: u64, source: Source, profile: Option<String>, path: &str) -> TabState {
        TabState {
            id,
            source,
            profile,
            path: path::normalize(path),
            raw: vec![],
            view: vec![],
            cursor: None,
            selected: BTreeSet::new(),
            anchor: None,
            sort: SortKey::Name,
            asc: true,
            show_hidden: false,
            filter: String::new(),
            back: vec![],
            fwd: vec![],
            loading: false,
            error: None,
            quick: String::new(),
            gen: 0,
            cursor_idx_hint: 0,
        }
    }

    pub fn has_parent(&self) -> bool {
        path::parent(&self.path).is_some()
    }
    fn off(&self) -> usize {
        usize::from(self.has_parent())
    }
    pub fn row_count(&self) -> usize {
        self.view.len() + self.off()
    }
    pub fn row_name(&self, row: usize) -> Option<&str> {
        if self.has_parent() && row == 0 {
            return Some(UP);
        }
        self.view.get(row - self.off()).map(|e| e.name.as_str())
    }
    pub fn row_entry(&self, row: usize) -> Option<&Entry> {
        if self.has_parent() && row == 0 {
            return None;
        }
        self.view.get(row.checked_sub(self.off())?)
    }
    pub fn index_of(&self, name: &str) -> Option<usize> {
        if name == UP && self.has_parent() {
            return Some(0);
        }
        self.view
            .iter()
            .position(|e| e.name == name)
            .map(|i| i + self.off())
    }
    pub fn cursor_index(&self) -> usize {
        match &self.cursor {
            Some(n) => self
                .index_of(n)
                .unwrap_or_else(|| self.cursor_idx_hint.min(self.row_count().saturating_sub(1))),
            None => 0,
        }
    }
    pub fn cursor_entry(&self) -> Option<&Entry> {
        self.row_entry(self.cursor_index())
    }

    // ---------- наполнение ----------

    pub fn rebuild_view(&mut self) {
        let mut v: Vec<Entry> = self
            .raw
            .iter()
            .filter(|e| self.show_hidden || !e.is_hidden())
            .filter(|e| filter_match(&self.filter, &e.name))
            .cloned()
            .collect();
        let (key, asc) = (self.sort, self.asc);
        v.sort_by(|a, b| {
            match (a.is_dir(), b.is_dir()) {
                (true, false) => return std::cmp::Ordering::Less,
                (false, true) => return std::cmp::Ordering::Greater,
                _ => {}
            }
            let by_name = natural_cmp(&a.name, &b.name);
            let o = match key {
                SortKey::Name => by_name,
                SortKey::Ext => path::extension(&a.name)
                    .cmp(&path::extension(&b.name))
                    .then(by_name),
                SortKey::Size => a.size.cmp(&b.size).then(by_name),
                SortKey::Modified => a.modified.cmp(&b.modified).then(by_name),
            };
            if asc {
                o
            } else {
                o.reverse()
            }
        });
        self.view = v;
        // выделение и курсор — по именам; пропавшие снимаются
        let names: BTreeSet<&str> = self.view.iter().map(|e| e.name.as_str()).collect();
        self.selected.retain(|n| names.contains(n.as_str()));
        if let Some(c) = &self.cursor {
            if self.index_of(c).is_none() {
                let i = self.cursor_idx_hint.min(self.row_count().saturating_sub(1));
                self.cursor = self.row_name(i).map(String::from);
            }
        }
        if self.cursor.is_none() && self.row_count() > 0 {
            self.cursor = self.row_name(0).map(String::from);
        }
    }

    /// Новый листинг той же папки (обновление) или другой (переход).
    pub fn set_listing(&mut self, raw: Vec<Entry>, same_dir: bool) {
        if !same_dir {
            self.selected.clear();
            self.anchor = None;
            self.cursor = None;
            self.cursor_idx_hint = 0;
            self.quick.clear();
        } else {
            self.cursor_idx_hint = self.cursor_index();
        }
        self.raw = raw;
        self.error = None;
        self.rebuild_view();
    }

    /// Курсор на конкретное имя (после создания/переименования).
    pub fn focus_name(&mut self, name: &str) {
        if self.index_of(name).is_some() {
            self.cursor = Some(name.to_string());
        }
    }

    // ---------- история ----------

    pub fn push_history(&mut self, new_path: &str) {
        if path::normalize(new_path) != self.path {
            self.back.push(self.path.clone());
            if self.back.len() > 100 {
                self.back.remove(0);
            }
            self.fwd.clear();
        }
    }
    pub fn pop_back(&mut self) -> Option<String> {
        let p = self.back.pop()?;
        self.fwd.push(self.path.clone());
        Some(p)
    }
    pub fn pop_forward(&mut self) -> Option<String> {
        let p = self.fwd.pop()?;
        self.back.push(self.path.clone());
        Some(p)
    }

    // ---------- курсор и выделение ----------

    pub fn set_cursor_index(&mut self, i: usize) {
        let i = i.min(self.row_count().saturating_sub(1));
        self.cursor = self.row_name(i).map(String::from);
        self.cursor_idx_hint = i;
    }

    pub fn click(&mut self, row: usize, ctrl: bool, shift: bool) {
        if row >= self.row_count() {
            return;
        }
        let name = self.row_name(row).unwrap_or(UP).to_string();
        if shift {
            let a = self
                .anchor
                .as_ref()
                .and_then(|a| self.index_of(a))
                .unwrap_or_else(|| self.cursor_index());
            let (lo, hi) = (a.min(row), a.max(row));
            if !ctrl {
                self.selected.clear();
            }
            for r in lo..=hi {
                if let Some(n) = self.row_name(r) {
                    if n != UP {
                        self.selected.insert(n.to_string());
                    }
                }
            }
        } else if ctrl {
            if name != UP && !self.selected.remove(&name) {
                self.selected.insert(name.clone());
            }
            self.anchor = Some(name.clone());
        } else {
            self.selected.clear();
            self.anchor = Some(name.clone());
        }
        self.cursor = Some(name);
        self.cursor_idx_hint = row;
    }

    /// Стрелки: `extend` (Shift) добавляет проходимые строки к выделению.
    pub fn move_cursor(&mut self, delta: isize, extend: bool) {
        let n = self.row_count();
        if n == 0 {
            return;
        }
        let cur = self.cursor_index();
        let next = (cur as isize + delta).clamp(0, n as isize - 1) as usize;
        if extend {
            if self.anchor.is_none() {
                self.anchor = self.row_name(cur).map(String::from);
            }
            let a = self
                .anchor
                .as_ref()
                .and_then(|a| self.index_of(a))
                .unwrap_or(cur);
            self.selected.clear();
            for r in a.min(next)..=a.max(next) {
                if let Some(nm) = self.row_name(r) {
                    if nm != UP {
                        self.selected.insert(nm.to_string());
                    }
                }
            }
        } else {
            self.anchor = self.row_name(next).map(String::from);
        }
        self.set_cursor_index(next);
    }

    /// Ins/Space в стиле Far: пометить и сдвинуться вниз.
    pub fn toggle_and_advance(&mut self) {
        let i = self.cursor_index();
        if let Some(n) = self.row_name(i).map(String::from) {
            if n != UP && !self.selected.remove(&n) {
                self.selected.insert(n);
            }
        }
        self.set_cursor_index(i + 1);
    }

    pub fn select_all(&mut self) {
        self.selected = self.view.iter().map(|e| e.name.clone()).collect();
    }
    pub fn select_none(&mut self) {
        self.selected.clear();
    }
    pub fn invert(&mut self) {
        let all: BTreeSet<String> = self.view.iter().map(|e| e.name.clone()).collect();
        self.selected = all.difference(&self.selected).cloned().collect();
    }
    /// Выделить/снять файлы по маске (папки не затрагиваются). Возвращает число совпавших.
    pub fn select_mask(&mut self, mask: &str, select: bool) -> usize {
        let m = Mask::parse(mask);
        let mut n = 0;
        for e in self
            .view
            .iter()
            .filter(|e| !e.is_dir() && m.is_match(&e.name))
        {
            n += 1;
            if select {
                self.selected.insert(e.name.clone());
            } else {
                self.selected.remove(&e.name);
            }
        }
        n
    }

    /// Объекты операции: выделенные, а если ничего — под курсором. Без `..`.
    pub fn targets(&self) -> Vec<Entry> {
        if !self.selected.is_empty() {
            return self
                .view
                .iter()
                .filter(|e| self.selected.contains(&e.name))
                .cloned()
                .collect();
        }
        self.cursor_entry().cloned().into_iter().collect()
    }

    /// Быстрый поиск набором текста. true — нашлось.
    pub fn type_ahead(&mut self, ch: char) -> bool {
        self.quick.push(ch);
        self.jump_quick()
    }
    pub fn quick_backspace(&mut self) -> bool {
        self.quick.pop();
        if self.quick.is_empty() {
            return false;
        }
        self.jump_quick()
    }
    fn jump_quick(&mut self) -> bool {
        let q = self.quick.to_lowercase();
        let found = self
            .view
            .iter()
            .position(|e| e.name.to_lowercase().starts_with(&q));
        match found {
            Some(i) => {
                self.set_cursor_index(i + self.off());
                true
            }
            None => false,
        }
    }

    pub fn set_sort(&mut self, key: SortKey) {
        if self.sort == key {
            self.asc = !self.asc;
        } else {
            self.sort = key;
            self.asc = true;
        }
        self.rebuild_view();
    }

    pub fn summary(&self) -> Summary {
        let mut s = Summary::default();
        for e in &self.view {
            let sel = self.selected.contains(&e.name);
            if e.is_dir() {
                s.dirs += 1;
                s.sel_dirs += usize::from(sel);
            } else {
                s.files += 1;
                s.total_bytes += e.size;
                if sel {
                    s.sel_files += 1;
                    s.sel_bytes += e.size;
                }
            }
        }
        s
    }
}

/// Сравнение панелей: какие файлы выделить слева/справа (нет напротив или
/// отличаются размером/временем; допуск 2 с на округление серверов).
pub fn compare_select(a: &TabState, b: &TabState) -> (BTreeSet<String>, BTreeSet<String>) {
    let find = |t: &TabState, n: &str| t.view.iter().find(|e| e.name == n && !e.is_dir()).cloned();
    let mut sa = BTreeSet::new();
    let mut sb = BTreeSet::new();
    for e in a.view.iter().filter(|e| !e.is_dir()) {
        match find(b, &e.name) {
            None => {
                sa.insert(e.name.clone());
            }
            Some(o) => {
                if e.size != o.size || (e.modified - o.modified).abs() > 2 {
                    if e.modified > o.modified + 2 || e.size != o.size && e.modified >= o.modified {
                        sa.insert(e.name.clone());
                    } else if o.modified > e.modified + 2 {
                        sb.insert(o.name.clone());
                    } else {
                        sa.insert(e.name.clone());
                        sb.insert(o.name.clone());
                    }
                }
            }
        }
    }
    for e in b.view.iter().filter(|e| !e.is_dir()) {
        if find(a, &e.name).is_none() {
            sb.insert(e.name.clone());
        }
    }
    (sa, sb)
}

// ---------- рабочие зоны ----------

pub struct Zone {
    pub tabs: Vec<TabState>,
    pub active: usize,
}

impl Zone {
    pub fn new() -> Zone {
        Zone {
            tabs: vec![],
            active: 0,
        }
    }
    pub fn current(&self) -> Option<&TabState> {
        self.tabs.get(self.active)
    }
    pub fn current_mut(&mut self) -> Option<&mut TabState> {
        self.tabs.get_mut(self.active)
    }
    pub fn tab_mut(&mut self, id: u64) -> Option<&mut TabState> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }
    pub fn tab(&self, id: u64) -> Option<&TabState> {
        self.tabs.iter().find(|t| t.id == id)
    }
    pub fn add(&mut self, t: TabState) {
        self.tabs.push(t);
        self.active = self.tabs.len() - 1;
    }
    /// Закрыть вкладку; активной станет соседняя. Возвращает закрытую.
    pub fn close(&mut self, idx: usize) -> Option<TabState> {
        if idx >= self.tabs.len() {
            return None;
        }
        let t = self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.active = 0;
        } else if self.active > idx || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
        }
        Some(t)
    }
    pub fn cycle(&mut self, delta: isize) {
        let n = self.tabs.len() as isize;
        if n > 0 {
            self.active = ((self.active as isize + delta).rem_euclid(n)) as usize;
        }
    }
}

impl Default for Zone {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::DemoFs;

    fn tab(entries: Vec<Entry>) -> TabState {
        let mut t = TabState::new(1, DemoFs::empty("t"), None, "/a");
        t.set_listing(entries, false);
        t
    }

    fn sample() -> Vec<Entry> {
        vec![
            Entry::file("b.txt", 20, 100),
            Entry::dir("zdir", 50),
            Entry::file("a10.log", 5, 300),
            Entry::file("a2.log", 7, 200),
            Entry::file(".hidden", 1, 10),
            Entry::dir("adir", 60),
        ]
    }

    #[test]
    fn sorting_and_hidden() {
        let mut t = tab(sample());
        let names: Vec<_> = t.view.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["adir", "zdir", "a2.log", "a10.log", "b.txt"],
            "папки сверху, естественный порядок, скрытые спрятаны"
        );
        t.show_hidden = true;
        t.rebuild_view();
        assert!(t.view.iter().any(|e| e.name == ".hidden"));
        t.set_sort(SortKey::Size);
        let sizes: Vec<_> = t
            .view
            .iter()
            .filter(|e| !e.is_dir())
            .map(|e| e.size)
            .collect();
        assert_eq!(sizes, vec![1, 5, 7, 20]);
        t.set_sort(SortKey::Size); // повтор — обратное направление, папки всё равно сверху
        assert!(t.view[0].is_dir() && t.view[1].is_dir());
        assert_eq!(t.view[2].size, 20);
        t.set_sort(SortKey::Ext);
        assert_eq!(t.sort, SortKey::Ext);
    }

    #[test]
    fn parent_row_and_cursor() {
        let mut t = tab(sample());
        assert!(t.has_parent());
        assert_eq!(t.row_name(0), Some(".."));
        assert_eq!(t.row_count(), 6);
        assert_eq!(t.cursor_index(), 0);
        t.move_cursor(1, false);
        assert_eq!(t.cursor.as_deref(), Some("adir"));
        t.move_cursor(100, false);
        assert_eq!(t.cursor.as_deref(), Some("b.txt"));
        t.move_cursor(-100, false);
        assert_eq!(t.cursor.as_deref(), Some(".."));
        let root = TabState::new(2, DemoFs::empty("r"), None, "/");
        assert!(!root.has_parent());
    }

    #[test]
    fn selection_survives_refresh_by_name() {
        let mut t = tab(sample());
        t.click(3, false, false); // a2.log
        t.click(5, true, false); // b.txt
        assert_eq!(
            t.selected.iter().cloned().collect::<Vec<_>>(),
            vec!["b.txt"],
            "ctrl+клик добавляет к пустому выделению"
        );
        // новый файл в начале списка сдвигает индексы, но не выделение
        let mut e = sample();
        e.push(Entry::file("0new", 1, 1));
        t.set_listing(e, true);
        assert!(t.selected.contains("b.txt"));
        assert_eq!(t.cursor.as_deref(), Some("b.txt"));
        // удалённый файл снимается из выделения
        let e2: Vec<_> = sample().into_iter().filter(|x| x.name != "b.txt").collect();
        t.set_listing(e2, true);
        assert!(t.selected.is_empty());
        assert!(t.cursor.is_some());
    }

    #[test]
    fn shift_ctrl_and_targets() {
        let mut t = tab(sample());
        t.click(1, false, false);
        t.click(4, false, true);
        assert_eq!(t.selected.len(), 4);
        t.click(0, false, true); // «..» в диапазон не попадает
        assert!(!t.selected.contains(".."));
        assert_eq!(t.targets().len(), t.selected.len());
        t.select_none();
        t.set_cursor_index(2);
        assert_eq!(t.targets().len(), 1, "без выделения — объект под курсором");
        t.set_cursor_index(0);
        assert!(t.targets().is_empty(), "«..» не является целью операции");
        t.toggle_and_advance();
        assert!(t.selected.is_empty());
        t.set_cursor_index(2);
        t.toggle_and_advance();
        assert_eq!(t.cursor_index(), 3);
        assert_eq!(t.selected.len(), 1);
        t.invert();
        assert_eq!(t.selected.len(), t.view.len() - 1);
    }

    #[test]
    fn mask_select_and_filter() {
        let mut t = tab(sample());
        assert_eq!(t.select_mask("*.log", true), 2);
        assert_eq!(t.selected.len(), 2);
        assert_eq!(t.select_mask("a2*", false), 1);
        assert_eq!(t.selected.len(), 1);
        t.filter = "log".into();
        t.rebuild_view();
        assert_eq!(t.view.len(), 2, "папки отфильтрованы, оба .log остались");
        assert!(t.selected.contains("a10.log"));
    }

    #[test]
    fn type_ahead() {
        let mut t = tab(sample());
        assert!(t.type_ahead('b'));
        assert_eq!(t.cursor.as_deref(), Some("b.txt"));
        t.quick.clear();
        assert!(t.type_ahead('a'));
        assert_eq!(t.cursor.as_deref(), Some("adir"));
        assert!(t.type_ahead('2'));
        assert_eq!(t.cursor.as_deref(), Some("a2.log"));
        assert!(!t.type_ahead('q'));
        assert!(t.quick_backspace());
    }

    #[test]
    fn history() {
        let mut t = tab(vec![]);
        t.push_history("/a/b");
        t.path = "/a/b".into();
        t.push_history("/a/b/c");
        t.path = "/a/b/c".into();
        assert_eq!(t.pop_back(), Some("/a/b".into()));
        t.path = "/a/b".into();
        assert_eq!(t.pop_forward(), Some("/a/b/c".into()));
        t.path = "/a/b/c".into();
        t.push_history("/x");
        assert!(t.fwd.is_empty());
        t.push_history("/a/b/c"); // повторный переход в ту же папку историю не засоряет
        assert_eq!(t.back.len(), 3);
    }

    #[test]
    fn compare() {
        let a = tab(vec![
            Entry::file("same", 5, 100),
            Entry::file("newer", 5, 200),
            Entry::file("onlya", 1, 1),
            Entry::file("diff", 9, 100),
        ]);
        let b = tab(vec![
            Entry::file("same", 5, 101),
            Entry::file("newer", 5, 100),
            Entry::file("onlyb", 1, 1),
            Entry::file("diff", 3, 150),
        ]);
        let (sa, sb) = compare_select(&a, &b);
        assert_eq!(
            sa.iter().cloned().collect::<Vec<_>>(),
            vec!["newer", "onlya"]
        );
        assert_eq!(
            sb.iter().cloned().collect::<Vec<_>>(),
            vec!["diff", "onlyb"]
        );
    }

    #[test]
    fn zone_tabs() {
        let mk = |id| TabState::new(id, DemoFs::empty("z"), None, "/");
        let mut z = Zone::new();
        z.add(mk(1));
        z.add(mk(2));
        z.add(mk(3));
        assert_eq!(z.active, 2);
        z.close(2);
        assert_eq!(
            z.active, 1,
            "после закрытия последней активной — предыдущая"
        );
        z.active = 0;
        z.close(0);
        assert_eq!(z.tabs.len(), 1);
        assert_eq!(z.tabs[z.active].id, 2);
        z.add(mk(3));
        z.add(mk(4));
        assert_eq!(z.active, 2);
        z.cycle(1);
        assert_eq!(z.active, 0, "циклический переход");
        z.cycle(-1);
        assert_eq!(z.active, 2);
        z.active = 2;
        z.close(0);
        assert_eq!(
            z.tabs[z.active].id, 4,
            "закрытие вкладки левее активной не сдвигает выбор"
        );
        assert!(z.close(9).is_none());
        z.close(1);
        z.close(0);
        assert!(z.current().is_none());
    }
}
