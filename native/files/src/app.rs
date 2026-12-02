//! Контроллер окна: состояние двух зон, отрисовка, навигация, вкладки.
//! Остальное — в `ops` (файловые операции), `conn` (подключения), `keys`, `bind`.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::fmt;
use crate::local::LocalFs;
use crate::pane::*;
use crate::path;
use crate::profiles::*;
use crate::queue::*;
use crate::transfer::Conflict;
use crate::vfs::*;
use crate::{Crumb, FileRow, JobRow, MainWindow, MenuEntry, TabInfo, Toast, ZoneView};

pub const INFO: i32 = 0;
pub const SUCCESS: i32 = 1;
pub const WARNING: i32 = 2;
pub const ERROR: i32 = 3;

pub type Cont = Box<dyn FnOnce(&Rc<App>)>;
pub type SrcCont = Box<dyn FnOnce(&Rc<App>, Result<Source, String>)>;
/// Как открыть локальный файл во внешней программе (F4/Enter).
pub type Opener = Arc<dyn Fn(&std::path::Path) + Send + Sync>;
pub type InputCont = Box<dyn FnOnce(&Rc<App>, String)>;
pub type InputValidator = Box<dyn Fn(&str) -> Result<(), String>>;
pub type CopyCont = Box<dyn FnOnce(&Rc<App>, String, i32)>;
pub type PasswordCont = Box<dyn FnOnce(&Rc<App>, Option<(String, bool)>)>;

/// Открыть локальный файл системной программой (F4/Enter). Без крейта
/// opener: на Windows его нет в офлайн-кэше, `start` справляется.
fn open_with_system(path: &std::path::Path) {
    #[cfg(windows)]
    let result = std::process::Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(path)
        .spawn();
    #[cfg(not(windows))]
    let result = std::process::Command::new("xdg-open").arg(path).spawn();
    if let Err(e) = result {
        log::warn!("не удалось открыть {}: {e}", path.display());
    }
}

/// Подключение, которое хост-приложение уже установило: менеджер
/// открывает его во вкладке без вопроса о пароле (пароль остаётся
/// только в памяти процесса).
#[derive(Clone, Debug)]
pub struct Bootstrap {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// Зона для вкладки: 0 — левая, 1 — правая.
    pub zone: usize,
    /// Стартовый каталог вкладки (например, каталог кассового ПО);
    /// пусто — домашний каталог пользователя SFTP.
    pub start_dir: String,
}

pub struct AppParams {
    pub data_dir: PathBuf,
    pub secrets: Option<Arc<dyn SecretStore>>,
    /// добавить демо-профили «Касса-1/2» при пустом списке
    pub demo_profiles: bool,
    /// восстановить вкладки прошлой сессии
    pub restore_session: bool,
    /// как открыть локальный файл во внешней программе (F4/Enter); по умолчанию — система
    pub opener: Option<Opener>,
    /// сразу открыть соединение хоста во вкладке зоны
    pub bootstrap: Option<Bootstrap>,
    /// имя темы CashControl: light / dark / vice-light / vice-dark
    pub theme: String,
}

impl AppParams {
    pub fn new(data_dir: PathBuf) -> Self {
        AppParams {
            data_dir,
            secrets: None,
            demo_profiles: true,
            restore_session: true,
            opener: None,
            bootstrap: None,
            theme: "vice-dark".into(),
        }
    }
}

pub enum MenuCtx {
    None,
    Row { zone: usize, row: usize },
    Tab { zone: usize, idx: usize },
    Conn { zone: usize, items: Vec<ConnItem> },
    Fav { zone: usize, paths: Vec<String> },
    EditorFont,
}

#[derive(Clone, Debug)]
pub enum ConnItem {
    Local,
    LocalPath(String),
    Profile(String),
    Manage,
    Disconnect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hist {
    Push,
    None,
    Back,
    Forward,
}

pub struct ZoneRender {
    pub tab_id: u64,
    pub rows: Vec<FileRow>,
    /// имя -> номер строки (с учётом «..»): диффы выделения за O(изменений), а не O(строк)
    pub index: HashMap<String, usize>,
    pub prev_sel: std::collections::BTreeSet<String>,
    pub prev_cursor: usize,
    pub summary: Summary,
}

pub struct ZoneModels {
    pub tabs: Rc<VecModel<TabInfo>>,
    pub crumbs: Rc<VecModel<Crumb>>,
    pub rows: Rc<VecModel<FileRow>>,
}

pub struct EditSession {
    pub local: PathBuf,
    pub abort: tokio::task::AbortHandle,
}

pub struct State {
    pub zones: [Zone; 2],
    pub active: usize,
    pub next_tab_id: u64,
    pub profiles: Profiles,
    pub secrets: Arc<dyn SecretStore>,
    pub local: Source,
    pub sources: HashMap<String, Source>,
    pub jobs: Vec<JobSnapshot>,
    pub job_ids: HashMap<JobId, (String, String)>,
    pub status: String,
    pub last_click: Option<(usize, usize, Instant)>,
    pub quick_at: Option<Instant>,
    pub render: [Option<ZoneRender>; 2],
    pub dir_sizes: HashMap<(u64, String), u64>,
    pub closing: bool,
    // диалоги
    pub confirm_cont: Option<Cont>,
    pub input_cont: Option<InputCont>,
    pub input_validate: Option<InputValidator>,
    pub copy_cont: Option<CopyCont>,
    pub conflicts: VecDeque<(Conflict, crate::queue::ConflictTicket)>,
    pub pw_cont: Option<PasswordCont>,
    pub hk_reply: Option<std::sync::mpsc::Sender<crate::sftp::PromptAnswer>>,
    pub menu: MenuCtx,
    pub conn_selected: Option<String>,
    pub view_target: Option<(Source, String, String)>,
    pub view_full_text: String,
    pub view_size: u64,
    pub view_raw_bytes: Vec<u8>,
    pub view_enc: usize,
    pub view_crlf: bool,
    pub editor: crate::editor::CodeEditorState,
    pub props_ctx: Option<(u64, String, Entry)>,
    pub edits: Vec<EditSession>,
    pub pending_restore: Vec<(usize, usize, SavedTab)>,
    pub restore_active: Option<[usize; 2]>,
    pub user_tabbed: bool,
    pub conn_conts: HashMap<u64, SrcCont>,
    pub next_req: u64,
    pub favs: std::collections::BTreeMap<String, Vec<String>>,
}

pub struct App {
    pub id: u64,
    pub win: slint::Weak<MainWindow>,
    pub rt: tokio::runtime::Runtime,
    pub dir: PathBuf,
    pub opener: Opener,
    pub queue: TransferQueue,
    pub st: RefCell<State>,
    pub models: [ZoneModels; 2],
    pub toasts: Rc<VecModel<Toast>>,
    pub jobs_model: Rc<VecModel<JobRow>>,
    pub save_timer: slint::Timer,
}

thread_local! {
    static APPS: RefCell<HashMap<u64, Weak<App>>> = RefCell::new(HashMap::new());
}
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn app_by_id(id: u64) -> Option<Rc<App>> {
    APPS.with(|m| m.borrow().get(&id).and_then(Weak::upgrade))
}

fn zone_models() -> ZoneModels {
    ZoneModels {
        tabs: Rc::new(VecModel::default()),
        crumbs: Rc::new(VecModel::default()),
        rows: Rc::new(VecModel::default()),
    }
}

impl App {
    pub fn ui(&self) -> MainWindow {
        self.win.upgrade().expect("окно уничтожено")
    }

    pub fn new(win: &MainWindow, mut p: AppParams) -> Rc<App> {
        // Bootstrap с паролем от хоста: восстановление прошлой сессии
        // начнёт дозвон по профилю без секрета и вызовет запрос пароля
        // раньше самого bootstrap — не восстанавливаем.
        if p.bootstrap.is_some() {
            p.restore_session = false;
        }
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .build()
            .expect("tokio runtime");
        let _ = std::fs::create_dir_all(&p.data_dir);
        let mut profiles = Profiles::load(&p.data_dir);
        if p.demo_profiles && profiles.list.is_empty() {
            for (name, host) in [("Касса-1 (демо)", "demo-1"), ("Касса-2 (демо)", "demo-2")]
            {
                let pid = profiles.new_id(name);
                profiles.upsert(Profile {
                    id: pid,
                    name: name.into(),
                    kind: ProfileKind::Demo,
                    host: host.into(),
                    user: "tc".into(),
                    port: 22,
                    ..Default::default()
                });
            }
        }
        let secrets: Arc<dyn SecretStore> = p
            .secrets
            .unwrap_or_else(|| Arc::new(MemorySecrets::default()));
        let opener: Opener = p.opener.unwrap_or_else(|| Arc::new(open_with_system));
        let local: Source = Arc::new(LocalFs);
        let app_id = id;
        let queue = TransferQueue::new(rt.handle().clone(), move |ev| {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(a) = app_by_id(app_id) {
                    a.on_queue_event(ev);
                }
            });
        });
        let st = State {
            zones: [Zone::new(), Zone::new()],
            active: 0,
            next_tab_id: 1,
            profiles,
            secrets,
            local,
            sources: HashMap::new(),
            jobs: vec![],
            job_ids: HashMap::new(),
            status: String::new(),
            last_click: None,
            quick_at: None,
            render: [None, None],
            dir_sizes: HashMap::new(),
            closing: false,
            confirm_cont: None,
            input_cont: None,
            input_validate: None,
            copy_cont: None,
            conflicts: VecDeque::new(),
            pw_cont: None,
            hk_reply: None,
            menu: MenuCtx::None,
            conn_selected: None,
            view_target: None,
            view_full_text: String::new(),
            view_size: 0,
            view_raw_bytes: Vec::new(),
            view_enc: 0,
            view_crlf: false,
            editor: crate::editor::CodeEditorState::new(),
            props_ctx: None,
            edits: vec![],
            pending_restore: vec![],
            restore_active: None,
            user_tabbed: false,
            conn_conts: HashMap::new(),
            next_req: 1,
            favs: crate::profiles::read_json(&p.data_dir.join("favorites.json"))
                .unwrap_or_default(),
        };
        let app = Rc::new(App {
            id,
            win: win.as_weak(),
            rt,
            dir: p.data_dir.clone(),
            opener,
            queue,
            st: RefCell::new(st),
            models: [zone_models(), zone_models()],
            toasts: Rc::new(VecModel::default()),
            jobs_model: Rc::new(VecModel::default()),
            save_timer: slint::Timer::default(),
        });
        APPS.with(|m| m.borrow_mut().insert(id, Rc::downgrade(&app)));
        app.init_ui();
        crate::bind::bind(&app);
        if p.restore_session {
            app.restore_session();
        }
        if app.st.borrow().zones.iter().all(|z| z.tabs.is_empty()) {
            app.default_tabs();
        }
        if let Some(b) = p.bootstrap {
            app.bootstrap_connect(b);
        }
        app
    }

    fn init_ui(self: &Rc<Self>) {
        let ui = self.ui();
        ui.set_left_tabs(ModelRc::from(self.models[0].tabs.clone()));
        ui.set_left_crumbs(ModelRc::from(self.models[0].crumbs.clone()));
        ui.set_left_rows(ModelRc::from(self.models[0].rows.clone()));
        ui.set_right_tabs(ModelRc::from(self.models[1].tabs.clone()));
        ui.set_right_crumbs(ModelRc::from(self.models[1].crumbs.clone()));
        ui.set_right_rows(ModelRc::from(self.models[1].rows.clone()));
        ui.set_toasts(ModelRc::from(self.toasts.clone()));
        ui.set_jobs(ModelRc::from(self.jobs_model.clone()));
        ui.set_queue_text("Очередь".into());
    }

    // ---------- асинхронность ----------

    /// Выполнить future на фоновом runtime, результат применить в UI-потоке.
    pub fn spawn_ui<T, Fut, F>(self: &Rc<Self>, fut: Fut, then: F)
    where
        T: Send + 'static,
        Fut: Future<Output = T> + Send + 'static,
        F: FnOnce(&Rc<App>, T) + Send + 'static,
    {
        let id = self.id;
        self.rt.spawn(async move {
            let r = fut.await;
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = app_by_id(id) {
                    then(&app, r);
                }
            });
        });
    }

    // ---------- уведомления ----------

    pub fn notify(&self, text: &str, level: i32) {
        self.toasts.push(Toast {
            text: text.into(),
            level,
        });
        let toasts = self.toasts.clone();
        slint::Timer::single_shot(
            Duration::from_millis(if level == ERROR { 7000 } else { 4000 }),
            move || {
                if toasts.row_count() > 0 {
                    toasts.remove(0);
                }
            },
        );
    }

    pub fn set_status(&self, text: &str) {
        self.st.borrow_mut().status = text.to_string();
        self.ui().set_status_text(text.into());
    }

    // ---------- доступ к вкладкам ----------

    pub fn active_zone(&self) -> usize {
        self.st.borrow().active
    }

    pub fn other_zone(&self) -> usize {
        1 - self.active_zone()
    }

    pub fn find_tab(&self, id: u64) -> Option<(usize, usize)> {
        let s = self.st.borrow();
        for z in 0..2 {
            if let Some(i) = s.zones[z].tabs.iter().position(|t| t.id == id) {
                return Some((z, i));
            }
        }
        None
    }

    pub fn with_tab<R>(&self, id: u64, f: impl FnOnce(&mut TabState) -> R) -> Option<R> {
        let (z, i) = self.find_tab(id)?;
        let mut s = self.st.borrow_mut();
        s.zones[z].tabs.get_mut(i).map(f)
    }

    pub fn with_cur<R>(&self, zone: usize, f: impl FnOnce(&mut TabState) -> R) -> Option<R> {
        let mut s = self.st.borrow_mut();
        s.zones[zone].current_mut().map(f)
    }

    pub fn cur_id(&self, zone: usize) -> Option<u64> {
        self.st.borrow().zones[zone].current().map(|t| t.id)
    }

    // ---------- отрисовка ----------

    fn row_of(t: &TabState, idx: usize, sizes: &HashMap<(u64, String), u64>) -> FileRow {
        let cursor = idx == t.cursor_index();
        if t.has_parent() && idx == 0 {
            return FileRow {
                name: "..".into(),
                kind: 2,
                size: "".into(),
                modified: "".into(),
                mode: "".into(),
                selected: false,
                cursor,
                hidden: false,
            };
        }
        let e = t
            .row_entry(idx)
            .cloned()
            .unwrap_or_else(|| Entry::file("", 0, 0));
        let kind = match e.kind {
            EntryKind::Dir => 1,
            EntryKind::Symlink if e.link_to_dir => 4,
            EntryKind::Symlink => 3,
            EntryKind::File => 0,
        };
        let size = if e.is_dir() {
            match sizes.get(&(t.id, e.name.clone())) {
                Some(b) => fmt::size(*b),
                None => "‹папка›".into(),
            }
        } else {
            fmt::size(e.size)
        };
        FileRow {
            name: e.name.clone().into(),
            kind,
            size: size.into(),
            modified: fmt::datetime(e.modified).into(),
            mode: e.mode.map(fmt::rwx).unwrap_or_default().into(),
            selected: t.selected.contains(&e.name),
            cursor,
            hidden: e.is_hidden(),
        }
    }

    fn zone_view(&self, zone: usize) -> ZoneView {
        let s = self.st.borrow();
        let z = &s.zones[zone];
        let Some(t) = z.current() else {
            return ZoneView {
                active: s.active == zone,
                has_tab: false,
                ..Default::default()
            };
        };
        let sum = match s.render[zone].as_ref() {
            Some(r) if r.tab_id == t.id => {
                // базовые величины каталога — из кэша; выбранное — по самому выделению (O(выбранных))
                let mut sm = r.summary.clone();
                sm.sel_dirs = 0;
                sm.sel_files = 0;
                sm.sel_bytes = 0;
                let off = usize::from(t.has_parent());
                for n in &t.selected {
                    if let Some(i) = r.index.get(n) {
                        if let Some(e) = t.view.get(i - off) {
                            if e.is_dir() {
                                sm.sel_dirs += 1
                            } else {
                                sm.sel_files += 1;
                                sm.sel_bytes += e.size
                            }
                        }
                    }
                }
                sm
            }
            _ => t.summary(),
        };
        let (kind, label) = match t.source.kind() {
            SourceKind::Local => (0, t.source.label()),
            SourceKind::Sftp => (1, t.source.label()),
            SourceKind::Demo => (2, t.source.label()),
        };
        let selected = if sum.sel_dirs + sum.sel_files > 0 {
            format!(
                "Выбрано: {} · {}",
                fmt::plural(
                    sum.sel_dirs + sum.sel_files,
                    "объект",
                    "объекта",
                    "объектов"
                ),
                fmt::size(sum.sel_bytes)
            )
        } else {
            String::new()
        };
        ZoneView {
            active: s.active == zone,
            has_tab: true,
            source_label: label.into(),
            source_kind: kind,
            path: t.path.clone().into(),
            can_back: !t.back.is_empty(),
            can_fwd: !t.fwd.is_empty(),
            can_up: t.has_parent(),
            show_hidden: t.show_hidden,
            sort_col: match t.sort {
                SortKey::Name | SortKey::Ext => 0,
                SortKey::Size => 1,
                SortKey::Modified => 2,
            },
            sort_asc: t.asc,
            summary: format!(
                "{} · {} · {}",
                fmt::plural(sum.dirs, "папка", "папки", "папок"),
                fmt::plural(sum.files, "файл", "файла", "файлов"),
                fmt::size(sum.total_bytes)
            )
            .into(),
            selected_summary: selected.into(),
            loading: t.loading,
            error: t.error.clone().unwrap_or_default().into(),
            quick: t.quick.clone().into(),
            cursor_row: t.cursor_index() as i32,
            filter_active: !t.filter.trim().is_empty(),
        }
    }

    /// Полная отрисовка зоны: вкладки, крошки, строки, статус.
    pub fn render_zone(&self, zone: usize) {
        let ui = self.ui();
        let (tabs, cur, crumbs, rows, rid, filter) = {
            let s = self.st.borrow();
            let z = &s.zones[zone];
            let tabs: Vec<TabInfo> = z
                .tabs
                .iter()
                .map(|t| TabInfo {
                    title: tab_title(t).into(),
                    tip: format!("{} · {}", t.source.label(), t.path).into(),
                    kind: match t.source.kind() {
                        SourceKind::Local => 0,
                        SourceKind::Sftp => 1,
                        SourceKind::Demo => 2,
                    },
                    busy: t.loading,
                })
                .collect();
            match z.current() {
                Some(t) => {
                    let crumbs: Vec<Crumb> = path::ancestors(&t.path)
                        .into_iter()
                        .map(|(l, p)| Crumb {
                            label: l.into(),
                            path: p.into(),
                        })
                        .collect();
                    let rows: Vec<FileRow> = (0..t.row_count())
                        .map(|i| Self::row_of(t, i, &s.dir_sizes))
                        .collect();
                    (
                        tabs,
                        z.active as i32,
                        crumbs,
                        rows,
                        Some(t.id),
                        t.filter.clone(),
                    )
                }
                None => (tabs, -1, vec![], vec![], None, String::new()),
            }
        };
        let m = &self.models[zone];
        m.tabs.set_vec(tabs);
        m.crumbs.set_vec(crumbs);
        m.rows.set_vec(rows.clone());
        let rcache = {
            let s = self.st.borrow();
            match (rid, s.zones[zone].current()) {
                (Some(tab_id), Some(t)) => {
                    let off = usize::from(t.has_parent());
                    let index: HashMap<String, usize> = t
                        .view
                        .iter()
                        .enumerate()
                        .map(|(i, e)| (e.name.clone(), i + off))
                        .collect();
                    Some(ZoneRender {
                        tab_id,
                        rows,
                        index,
                        prev_sel: t.selected.clone(),
                        prev_cursor: t.cursor_index(),
                        summary: t.summary(),
                    })
                }
                _ => None,
            }
        };
        self.st.borrow_mut().render[zone] = rcache;
        let v = self.zone_view(zone);
        if zone == 0 {
            ui.set_left_view(v);
            ui.set_left_tab_current(cur);
            ui.set_left_filter(filter.into());
        } else {
            ui.set_right_view(v);
            ui.set_right_tab_current(cur);
            ui.set_right_filter(filter.into());
        }
        ui.set_active_zone(self.active_zone() as i32);
        self.sync_ctx_bar();
    }

    /// Лёгкая отрисовка: только изменившиеся флаги курсора/выделения и статус.
    /// Стоимость пропорциональна числу изменённых строк, а не размеру каталога.
    pub fn render_flags(&self, zone: usize) {
        let ok = {
            let s = self.st.borrow();
            match (s.zones[zone].current(), s.render[zone].as_ref()) {
                (Some(t), Some(r)) => r.tab_id == t.id && r.rows.len() == t.row_count(),
                _ => false,
            }
        };
        if !ok {
            self.render_zone(zone);
            return;
        }
        let changed: Vec<usize> = {
            let mut s = self.st.borrow_mut();
            let (sel, cur) = {
                let t = s.zones[zone].current().unwrap();
                (t.selected.clone(), t.cursor_index())
            };
            let r = s.render[zone].as_mut().unwrap();
            let mut idx: Vec<usize> = vec![];
            for n in r.prev_sel.symmetric_difference(&sel) {
                if let Some(i) = r.index.get(n) {
                    idx.push(*i);
                }
            }
            idx.push(r.prev_cursor);
            idx.push(cur);
            idx.sort_unstable();
            idx.dedup();
            for i in &idx {
                if let Some(row) = r.rows.get_mut(*i) {
                    let is_sel = row.kind != 2 && sel.contains(row.name.as_str());
                    row.selected = is_sel;
                    row.cursor = *i == cur;
                }
            }
            r.prev_sel = sel;
            r.prev_cursor = cur;
            idx
        };
        {
            let s = self.st.borrow();
            let r = s.render[zone].as_ref().unwrap();
            for i in &changed {
                if let Some(row) = r.rows.get(*i) {
                    self.models[zone].rows.set_row_data(*i, row.clone());
                }
            }
        }
        let v = self.zone_view(zone);
        let ui = self.ui();
        if zone == 0 {
            ui.set_left_view(v);
        } else {
            ui.set_right_view(v);
        }
        self.sync_ctx_bar();
    }

    pub fn render_all(&self) {
        self.render_zone(0);
        self.render_zone(1);
    }

    // ---------- вкладки ----------

    pub fn new_tab_id(&self) -> u64 {
        let mut s = self.st.borrow_mut();
        let id = s.next_tab_id;
        s.next_tab_id += 1;
        id
    }

    /// Открыть вкладку в зоне и загрузить `path`.
    pub fn open_tab(
        self: &Rc<Self>,
        zone: usize,
        source: Source,
        profile: Option<String>,
        path: &str,
    ) -> u64 {
        let id = self.new_tab_id();
        {
            let mut s = self.st.borrow_mut();
            s.zones[zone].add(TabState::new(id, source, profile, path));
            s.active = zone;
        }
        self.render_zone(zone);
        self.render_zone(1 - zone);
        self.load_dir(id, path, Hist::None, None);
        self.schedule_save();
        id
    }

    pub fn default_tabs(self: &Rc<Self>) {
        let local = self.st.borrow().local.clone();
        for z in 0..2 {
            let id = self.new_tab_id();
            self.st.borrow_mut().zones[z].add(TabState::new(id, local.clone(), None, "/"));
            let src = local.clone();
            self.spawn_ui(async move { src.home().await }, move |app, home| {
                let p = home.unwrap_or_else(|_| "/".into());
                app.load_dir(id, &p, Hist::None, None);
            });
        }
        self.st.borrow_mut().active = 0;
        self.render_all();
    }

    pub fn tab_activate(self: &Rc<Self>, zone: usize, idx: usize) {
        {
            let mut s = self.st.borrow_mut();
            if idx >= s.zones[zone].tabs.len() {
                return;
            }
            s.zones[zone].active = idx;
            s.active = zone;
            s.user_tabbed = true;
        }
        self.render_all();
        self.schedule_save();
    }

    pub fn tab_close(self: &Rc<Self>, zone: usize, idx: usize) {
        let tab = {
            let mut s = self.st.borrow_mut();
            if s.zones[zone].tabs.len() <= 1 && s.zones[1 - zone].tabs.is_empty() {
                return; // последнюю вкладку приложения не закрываем
            }
            s.zones[zone].close(idx)
        };
        if let Some(t) = tab {
            self.st
                .borrow_mut()
                .dir_sizes
                .retain(|(id, _), _| *id != t.id);
        }
        // зона без вкладок получает локальную, чтобы не оставаться пустой
        if self.st.borrow().zones[zone].tabs.is_empty() {
            let local = self.st.borrow().local.clone();
            self.open_tab(zone, local, None, "/");
            self.spawn_home(zone);
        } else {
            self.render_zone(zone);
        }
        self.schedule_save();
    }

    fn spawn_home(self: &Rc<Self>, zone: usize) {
        if let Some(id) = self.cur_id(zone) {
            let src = self.st.borrow().local.clone();
            self.spawn_ui(async move { src.home().await }, move |app, h| {
                if let Ok(h) = h {
                    app.load_dir(id, &h, Hist::None, None);
                }
            });
        }
    }

    pub fn tab_duplicate(self: &Rc<Self>, zone: usize, idx: usize) {
        let info = {
            let s = self.st.borrow();
            s.zones[zone].tabs.get(idx).map(|t| {
                (
                    t.source.clone(),
                    t.profile.clone(),
                    t.path.clone(),
                    t.sort,
                    t.asc,
                    t.show_hidden,
                )
            })
        };
        if let Some((src, prof, p, sort, asc, hidden)) = info {
            let id = self.open_tab(zone, src, prof, &p);
            self.with_tab(id, |t| {
                t.sort = sort;
                t.asc = asc;
                t.show_hidden = hidden;
            });
        }
    }

    pub fn tab_to_other_zone(self: &Rc<Self>, zone: usize, idx: usize) {
        let moved = {
            let mut s = self.st.borrow_mut();
            if s.zones[zone].tabs.len() <= 1 {
                None // зона не должна остаться без вкладок
            } else {
                s.zones[zone].close(idx)
            }
        };
        match moved {
            Some(t) => {
                {
                    let mut s = self.st.borrow_mut();
                    s.zones[1 - zone].add(t);
                    s.active = 1 - zone;
                }
                self.render_all();
                self.schedule_save();
            }
            None => self.notify("В зоне должна остаться хотя бы одна вкладка", WARNING),
        }
    }

    pub fn cycle_tab(self: &Rc<Self>, delta: isize) {
        let z = self.active_zone();
        self.st.borrow_mut().zones[z].cycle(delta);
        self.render_zone(z);
        self.schedule_save();
    }

    pub fn switch_zone(self: &Rc<Self>) {
        let z = 1 - self.active_zone();
        self.st.borrow_mut().active = z;
        self.render_all();
    }

    /// Контекстная панель действий + заголовок окна (по активной зоне).
    pub fn sync_ctx_bar(&self) {
        let ui = self.ui();
        let z = self.active_zone();
        let (mode, count, title) = {
            let s = self.st.borrow();
            let title = s.zones[1]
                .current()
                .or_else(|| s.zones[0].current())
                .filter(|t| t.source.kind() == SourceKind::Sftp)
                .map(|t| format!("Файлы — {}", t.source.label()))
                .unwrap_or_else(|| "Файлы".to_string());
            let (mode, count) = match s.zones[z].current() {
                Some(t) => {
                    let sel_n = t.selected.len();
                    if sel_n > 1 {
                        (3, sel_n as i32)
                    } else if sel_n == 1 {
                        let name = t.selected.iter().next().unwrap();
                        let is_dir = t
                            .view
                            .iter()
                            .find(|e| &e.name == name)
                            .map(|e| e.is_dir())
                            .unwrap_or(false);
                        (if is_dir { 2 } else { 1 }, 1)
                    } else {
                        match t.cursor_entry() {
                            Some(e) => (if e.is_dir() { 2 } else { 1 }, 1),
                            None => (0, 0),
                        }
                    }
                }
                None => (0, 0),
            };
            (mode, count, title)
        };
        ui.set_ctx_mode(mode);
        ui.set_ctx_count(count);
        ui.set_win_title(title.into());
    }

    pub fn set_active_zone(self: &Rc<Self>, z: usize) {
        if self.active_zone() != z {
            self.st.borrow_mut().active = z;
            self.render_all();
        }
    }

    // ---------- навигация ----------

    /// Загрузить каталог во вкладке. `focus` — имя, на которое поставить курсор.
    pub fn load_dir(self: &Rc<Self>, tab_id: u64, path: &str, hist: Hist, focus: Option<String>) {
        let np = path::normalize(path);
        let Some((src, gen)) = self.with_tab(tab_id, |t| {
            t.gen += 1;
            t.loading = true;
            (t.source.clone(), t.gen)
        }) else {
            return;
        };
        if let Some((z, _)) = self.find_tab(tab_id) {
            self.render_flags(z);
            self.render_tab_strip(z);
        }
        let p2 = np.clone();
        self.spawn_ui(async move { src.list(&p2).await }, move |app, res| {
            app.on_listed(tab_id, gen, np, hist, focus, res)
        });
    }

    fn render_tab_strip(&self, zone: usize) {
        let s = self.st.borrow();
        let v: Vec<TabInfo> = s.zones[zone]
            .tabs
            .iter()
            .map(|t| TabInfo {
                title: tab_title(t).into(),
                tip: format!("{} · {}", t.source.label(), t.path).into(),
                kind: match t.source.kind() {
                    SourceKind::Local => 0,
                    SourceKind::Sftp => 1,
                    SourceKind::Demo => 2,
                },
                busy: t.loading,
            })
            .collect();
        drop(s);
        self.models[zone].tabs.set_vec(v);
    }

    fn on_listed(
        self: &Rc<Self>,
        tab_id: u64,
        gen: u64,
        path: String,
        hist: Hist,
        focus: Option<String>,
        res: FsResult<Vec<Entry>>,
    ) {
        let Some((zone, _)) = self.find_tab(tab_id) else {
            return;
        };
        let stale = self.with_tab(tab_id, |t| t.gen != gen).unwrap_or(true);
        if stale {
            return; // пришёл ответ на устаревший запрос
        }
        match res {
            Ok(entries) => {
                self.with_tab(tab_id, |t| {
                    t.loading = false;
                    match hist {
                        Hist::Push => t.push_history(&path),
                        Hist::Back => {
                            t.pop_back();
                        }
                        Hist::Forward => {
                            t.pop_forward();
                        }
                        Hist::None => {}
                    }
                    let same = t.path == path;
                    t.path = path.clone();
                    t.set_listing(entries, same);
                    if let Some(f) = &focus {
                        t.focus_name(f);
                    }
                });
                self.st
                    .borrow_mut()
                    .dir_sizes
                    .retain(|(id, _), _| *id != tab_id);
            }
            Err(e) => {
                self.with_tab(tab_id, |t| {
                    t.loading = false;
                    t.error = Some(e.msg.clone());
                });
                if e.kind == ErrKind::Disconnected {
                    self.set_status(&e.msg);
                }
            }
        }
        self.render_zone(zone);
        self.schedule_save();
    }

    pub fn refresh(self: &Rc<Self>, zone: usize) {
        let cur = self.st.borrow().zones[zone]
            .current()
            .map(|t| (t.id, t.path.clone()));
        if let Some((id, p)) = cur {
            self.load_dir(id, &p, Hist::None, None);
        }
    }

    pub fn refresh_sources(self: &Rc<Self>, source_ids: &[String]) {
        for z in 0..2 {
            let hit = self.st.borrow().zones[z]
                .current()
                .map(|t| source_ids.contains(&t.source.id()))
                .unwrap_or(false);
            if hit {
                self.refresh(z);
            }
        }
    }

    pub fn navigate(self: &Rc<Self>, zone: usize, to: &str) {
        let Some((id, cur)) = self.st.borrow().zones[zone]
            .current()
            .map(|t| (t.id, t.path.clone()))
        else {
            return;
        };
        let target = path::join(&cur, to);
        self.load_dir(id, &target, Hist::Push, None);
    }

    pub fn go_up(self: &Rc<Self>, zone: usize) {
        let Some((id, cur)) = self.st.borrow().zones[zone]
            .current()
            .map(|t| (t.id, t.path.clone()))
        else {
            return;
        };
        if let Some(p) = path::parent(&cur) {
            let focus = path::file_name(&cur).or(Some(cur.trim_end_matches('/').to_string()));
            self.load_dir(id, &p, Hist::Push, focus);
        }
    }

    pub fn go_back(self: &Rc<Self>, zone: usize) {
        let Some((id, p)) = self.st.borrow().zones[zone]
            .current()
            .and_then(|t| t.back.last().cloned().map(|p| (t.id, p)))
        else {
            return;
        };
        self.load_dir(id, &p, Hist::Back, None);
    }

    pub fn go_forward(self: &Rc<Self>, zone: usize) {
        let Some((id, p)) = self.st.borrow().zones[zone]
            .current()
            .and_then(|t| t.fwd.last().cloned().map(|p| (t.id, p)))
        else {
            return;
        };
        self.load_dir(id, &p, Hist::Forward, None);
    }

    pub fn go_home(self: &Rc<Self>, zone: usize) {
        let Some((id, src, profile)) = self.st.borrow().zones[zone]
            .current()
            .map(|t| (t.id, t.source.clone(), t.profile.clone()))
        else {
            return;
        };
        let start = profile
            .and_then(|p| {
                self.st
                    .borrow()
                    .profiles
                    .get(&p)
                    .map(|x| x.start_dir.clone())
            })
            .filter(|s| !s.trim().is_empty());
        self.spawn_ui(async move { src.home().await }, move |app, h| {
            match (start, h) {
                (Some(s), _) => app.load_dir(id, &s, Hist::Push, None),
                (None, Ok(h)) => app.load_dir(id, &h, Hist::Push, None),
                (None, Err(e)) => app.notify(&e.msg, ERROR),
            }
        });
    }

    // ---------- фильтр / сортировка / скрытые ----------

    pub fn filter_edited(self: &Rc<Self>, zone: usize, text: String) {
        self.with_cur(zone, |t| {
            t.filter = text;
            t.rebuild_view();
        });
        self.render_zone(zone);
    }

    pub fn header_clicked(self: &Rc<Self>, zone: usize, col: i32) {
        let key = match col {
            1 => SortKey::Size,
            2 => SortKey::Modified,
            _ => SortKey::Name,
        };
        self.with_cur(zone, |t| t.set_sort(key));
        self.render_zone(zone);
        self.schedule_save();
    }

    pub fn toggle_hidden(self: &Rc<Self>, zone: usize) {
        self.with_cur(zone, |t| {
            t.show_hidden = !t.show_hidden;
            t.rebuild_view();
        });
        self.render_zone(zone);
        self.schedule_save();
    }

    // ---------- клики ----------

    pub fn row_clicked(self: &Rc<Self>, zone: usize, row: usize, ctrl: bool, shift: bool) {
        self.set_active_zone(zone);
        self.with_cur(zone, |t| {
            t.quick.clear();
            t.click(row, ctrl, shift);
        });
        // двойной клик = открыть
        let now = Instant::now();
        let dbl = {
            let mut s = self.st.borrow_mut();
            let d = matches!(s.last_click, Some((z, r, at)) if z == zone && r == row && now.duration_since(at) < Duration::from_millis(450))
                && !ctrl
                && !shift;
            s.last_click = if d { None } else { Some((zone, row, now)) };
            d
        };
        self.render_flags(zone);
        if dbl {
            self.open_cursor(zone);
        }
    }

    pub fn path_submitted(self: &Rc<Self>, zone: usize, p: String) {
        let t = p.trim();
        if t.is_empty() {
            return;
        }
        self.set_active_zone(zone);
        self.navigate(zone, t);
    }

    // ---------- сохранение сессии ----------

    pub fn schedule_save(self: &Rc<Self>) {
        let id = self.id;
        self.save_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(800),
            move || {
                if let Some(a) = app_by_id(id) {
                    a.save_session_now();
                }
            },
        );
    }

    pub fn save_session_now(&self) {
        let s = self.st.borrow();
        let mut sess = SavedSession {
            zones: [vec![], vec![]],
            active: [0, 0],
            active_zone: s.active,
            split: self.ui().get_split(),
        };
        for z in 0..2 {
            sess.active[z] = s.zones[z].active;
            for t in &s.zones[z].tabs {
                sess.zones[z].push(SavedTab {
                    profile: t.profile.clone(),
                    path: t.path.clone(),
                    sort: t.sort.as_str().into(),
                    asc: t.asc,
                    show_hidden: t.show_hidden,
                    filter: t.filter.clone(),
                });
            }
        }
        save_session(&self.dir, &sess);
    }

    pub fn restore_session(self: &Rc<Self>) {
        let Some(sess) = load_session(&self.dir) else {
            return;
        };
        let local = self.st.borrow().local.clone();
        self.ui().set_split(sess.split.clamp(0.2, 0.8));
        self.st.borrow_mut().restore_active = Some(sess.active);
        for z in 0..2 {
            for (pos, st) in sess.zones[z].iter().enumerate() {
                match &st.profile {
                    None => {
                        let id = self.new_tab_id();
                        let mut t = TabState::new(id, local.clone(), None, &st.path);
                        t.sort = SortKey::parse(&st.sort);
                        t.asc = st.asc;
                        t.show_hidden = st.show_hidden;
                        t.filter = st.filter.clone();
                        self.st.borrow_mut().zones[z].tabs.push(t);
                        self.load_dir(id, &st.path, Hist::None, None);
                    }
                    Some(_) => self
                        .st
                        .borrow_mut()
                        .pending_restore
                        .push((z, pos, st.clone())),
                }
            }
            let n = self.st.borrow().zones[z].tabs.len();
            self.st.borrow_mut().zones[z].active = sess.active[z].min(n.saturating_sub(1));
        }
        self.st.borrow_mut().active = sess.active_zone.min(1);
        self.render_all();
        self.restore_remote_tabs();
    }
}

pub fn tab_title(t: &TabState) -> String {
    let name = path::file_name(&t.path).unwrap_or_else(|| {
        if t.path.len() >= 2 && t.path.as_bytes()[1] == b':' {
            t.path[..2].to_string()
        } else {
            "/".into()
        }
    });
    match t.source.kind() {
        SourceKind::Local => name,
        _ => format!("{} · {}", t.source.label(), name),
    }
}

pub fn set_clipboard(text: &str) -> bool {
    match arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_string())) {
        Ok(()) => true,
        Err(_) => false,
    }
}

pub fn get_clipboard() -> Option<String> {
    arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok()
}

#[allow(dead_code)]
fn _unused(_: &Mutex<()>, _: &MenuEntry, _: &JobRow) {}
