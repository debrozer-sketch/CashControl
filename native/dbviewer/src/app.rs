//! Контроллер окна (widget.py): подключение, вкладки, консоль-складка,
//! диалоги-оверлеи, уведомления, закрытие. Остальное — в panel/tables/
//! console_ui/csv_dlg (всё это `impl App`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::console::{CompletionData, History};
use crate::consts::*;
use crate::db::{spawn_job, Conn, ConnFactory, DbResult, JobHandle};
use crate::grid::GridModel;
use crate::settings::Settings;
use crate::sql::{Meta, Order, Quick, SQL_DATABASES};
use crate::value::CellValueExt;
use crate::{MenuEntry, TabInfo, TableItem, Toast, ViewerWindow};

// уровни уведомлений (feedback.notify / Level)
pub const INFO: i32 = 0;
pub const SUCCESS: i32 = 1;
pub const WARNING: i32 = 2;
pub const ERROR: i32 = 3;

/// Запись аудита (`audit_log`): хост подключает свой журнал.
#[derive(Clone, Debug)]
pub struct AuditEvent {
    pub action_type: String,
    pub action_name: String,
    pub target: String,
    pub result: String,
    pub detail: String,
}
pub type AuditFn = Arc<dyn Fn(AuditEvent) + Send + Sync>;

/// Параметры подключения и хоста (`PostgresToolWindow.__init__`).
pub struct ViewerParams {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub passwords: Vec<String>,
    pub database: Option<String>,
    /// каталог настроек (`get_data_dir()`)
    pub data_dir: PathBuf,
    pub audit: Option<AuditFn>,
}

thread_local! {
    static APPS: RefCell<HashMap<u64, Weak<App>>> = RefCell::new(HashMap::new());
}
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn app_by_id(id: u64) -> Option<Rc<App>> {
    APPS.with(|m| m.borrow().get(&id).and_then(Weak::upgrade))
}

/// Вкладка = `_DataPanel`.
pub struct Tab {
    pub id: u64,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub grid: Rc<GridModel>,
    pub meta: Option<Meta>,
    pub page: i64,
    pub order: Option<Order>,
    pub filter_text: String,
    pub search_text: String,
    pub search_column: Option<String>,
    pub quick: Option<Quick>,
    pub total: i64,
    pub truncated: bool,
    pub size_idx: usize,
    // состояние контролов (восстанавливается при переключении вкладок)
    pub filter_edit: String,
    pub search_edit: String,
    pub search_cols: Vec<String>,
    pub search_col_idx: usize,
    pub lbl_search: String,
    pub lbl_search_err: bool,
    pub lbl_page: String,
    pub lbl_total: String,
    pub prev_en: bool,
    pub next_en: bool,
    pub busy: bool,
    pub seq: u64,
    pub cur_job: Option<JobHandle>,
    pub jobs: Vec<JobHandle>,
}

pub enum MenuCtx {
    None,
    Grid { console: bool, r: usize, c: usize },
    Table(String),
    History(Vec<String>),
    Bookmarks(usize),
}

pub struct CsvDlg {
    pub tab_id: u64,
    pub rows: Vec<Vec<String>>,
    pub ncols: usize,
    pub mapping: Vec<usize>, // индекс цели: 0 = пропустить, i+1 = колонка i
}

pub type Cont = Box<dyn FnOnce(&Rc<App>)>;
pub type InputCont = Box<dyn FnOnce(&Rc<App>, String)>;

pub struct State {
    pub current_db: String,
    pub server_version: String,
    pub connected: bool,
    pub closing: bool,
    pub busy: usize,
    pub jobs: Vec<JobHandle>,
    pub tabs: Vec<Tab>,
    pub active: Option<usize>,
    pub next_tab_id: u64,
    // левая панель
    pub tables_db: String,
    pub schema: String,
    pub tables: Vec<(String, String)>,
    pub shown: Vec<(String, String)>,
    pub tables_gen: u64,
    pub info_gen: u64,
    pub info_target: Option<(String, String)>,
    pub tables_jobs: Vec<JobHandle>,
    // консоль
    pub hist: History,
    pub bookmarks: Vec<(String, String)>,
    pub confirm_write: bool,
    pub console_job: Option<JobHandle>,
    pub console_jobs: Vec<JobHandle>,
    pub console_db: String,
    pub comp: CompletionData,
    pub comp_items: Vec<String>,
    pub comp_sel: usize,
    pub comp_open: bool,
    pub result_cols: Vec<String>,
    pub result_rows: Vec<Vec<crate::value::CellValue>>,
    pub completion_gen: u64,
    // диалоги
    pub confirm_cont: Option<Cont>,
    pub input_cont: Option<InputCont>,
    pub cell_text: String,
    pub menu: MenuCtx,
    pub csv: Option<CsvDlg>,
    pub search_timer_tab: Option<u64>,
}

pub struct App {
    pub id: u64,
    pub win: slint::Weak<ViewerWindow>,
    pub factory: ConnFactory,
    pub settings: Settings,
    pub audit: Option<AuditFn>,
    pub st: RefCell<State>,
    pub tabs_model: Rc<VecModel<TabInfo>>,
    pub tables_model: Rc<VecModel<TableItem>>,
    pub toasts: Rc<VecModel<Toast>>,
    pub console_grid: Rc<GridModel>,
    pub search_timer: slint::Timer,
    pub info_timer: slint::Timer,
}

impl App {
    pub fn ui(&self) -> ViewerWindow {
        self.win.upgrade().expect("окно DB Viewer уничтожено")
    }

    pub fn new(win: &ViewerWindow, p: ViewerParams) -> Rc<App> {
        let factory =
            ConnFactory::new(&p.host, p.port, &p.user, p.passwords, p.database.as_deref());
        let settings = Settings { dir: p.data_dir };
        let db = factory.database.clone();
        let app = Rc::new(App {
            id: NEXT_ID.fetch_add(1, Ordering::SeqCst),
            win: win.as_weak(),
            factory,
            audit: p.audit,
            st: RefCell::new(State {
                current_db: db.clone(),
                server_version: String::new(),
                connected: false,
                closing: false,
                busy: 0,
                jobs: vec![],
                tabs: vec![],
                active: None,
                next_tab_id: 1,
                tables_db: db.clone(),
                schema: "public".into(),
                tables: vec![],
                shown: vec![],
                tables_gen: 0,
                info_gen: 0,
                info_target: None,
                tables_jobs: vec![],
                hist: History::new(settings.history()),
                bookmarks: settings.bookmarks(),
                confirm_write: settings.confirm_write(),
                console_job: None,
                console_jobs: vec![],
                console_db: db,
                comp: CompletionData::default(),
                comp_items: vec![],
                comp_sel: 0,
                comp_open: false,
                result_cols: vec![],
                result_rows: vec![],
                completion_gen: 0,
                confirm_cont: None,
                input_cont: None,
                cell_text: String::new(),
                menu: MenuCtx::None,
                csv: None,
                search_timer_tab: None,
            }),
            settings,
            tabs_model: Rc::new(VecModel::default()),
            tables_model: Rc::new(VecModel::default()),
            toasts: Rc::new(VecModel::default()),
            console_grid: GridModel::new(),
            search_timer: slint::Timer::default(),
            info_timer: slint::Timer::default(),
        });
        APPS.with(|m| m.borrow_mut().insert(app.id, Rc::downgrade(&app)));
        app.init_ui();
        crate::bind::bind(&app);
        app
    }

    fn init_ui(self: &Rc<Self>) {
        let ui = self.ui();
        ui.set_tabs(ModelRc::from(self.tabs_model.clone()));
        ui.set_table_items(ModelRc::from(self.tables_model.clone()));
        ui.set_toasts(ModelRc::from(self.toasts.clone()));
        ui.set_size_labels(ModelRc::new(VecModel::from(
            size_labels()
                .into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>(),
        )));
        ui.set_size_index(DEFAULT_SIZE_INDEX as i32);
        ui.set_res_heads(self.console_grid.heads_model());
        ui.set_res_rows(self.console_grid.rows_model());
        ui.set_confirm_write(self.st.borrow().confirm_write);
        ui.set_console_status(format!("База: {}", self.st.borrow().console_db).into());
        ui.set_conn_label("Подключение…".into());
        let hist = self.st.borrow().hist.items.len();
        let _ = hist;
    }

    /// Запуск после показа окна (`QTimer.singleShot(0, self._connect)`).
    pub fn start(self: &Rc<Self>) {
        let id = self.id;
        slint::Timer::single_shot(Duration::ZERO, move || {
            if let Some(a) = app_by_id(id) {
                a.connect();
            }
        });
    }

    // ---------- фоновые задачи ----------

    pub fn spawn<T, W, F>(self: &Rc<Self>, database: Option<String>, work: W, then: F) -> JobHandle
    where
        T: Send + 'static,
        W: FnOnce(&Conn) -> DbResult<T> + Send + 'static,
        F: FnOnce(&Rc<App>, Result<T, String>) + Send + 'static,
    {
        let id = self.id;
        spawn_job(self.factory.clone(), database, work, move |res| {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = app_by_id(id) {
                    then(&app, res);
                }
            });
        })
    }

    pub fn audit(&self, name: &str, target: String, ok: bool, detail: String) {
        if let Some(a) = &self.audit {
            a(AuditEvent {
                action_type: "db_write".into(),
                action_name: name.into(),
                target,
                result: if ok { "success" } else { "error" }.into(),
                detail,
            });
        }
    }

    // ---------- уведомления / busy ----------

    pub fn notify(&self, text: &str, level: i32) {
        self.toasts.push(Toast {
            text: text.into(),
            level,
        });
        let toasts = self.toasts.clone();
        slint::Timer::single_shot(
            Duration::from_millis(if level == ERROR { 7000 } else { 4500 }),
            move || {
                if slint::Model::row_count(&*toasts) > 0 {
                    toasts.remove(0);
                }
            },
        );
    }

    pub fn busy_start(&self) {
        let mut s = self.st.borrow_mut();
        s.busy += 1;
        drop(s);
        self.ui().set_busy(true);
    }

    pub fn busy_stop(&self) {
        let mut s = self.st.borrow_mut();
        s.busy = s.busy.saturating_sub(1);
        let on = s.busy > 0;
        drop(s);
        self.ui().set_busy(on);
    }

    // ---------- подключение ----------

    pub fn connect(self: &Rc<Self>) {
        {
            let s = self.st.borrow();
            if s.connected || s.closing {
                return;
            }
        }
        self.busy_start();
        self.ui().set_conn_label("Подключение…".into());
        let h = self.spawn(
            None,
            |c: &Conn| {
                let dbs: Vec<String> = c
                    .query(SQL_DATABASES)?
                    .rows
                    .iter()
                    .map(|r| r[0].as_str())
                    .collect();
                let version = c.sess_version()?;
                Ok((dbs, version))
            },
            |app, res| {
                app.busy_stop();
                match res {
                    Ok((dbs, version)) => app.on_connected(dbs, version),
                    Err(m) => {
                        let ui = app.ui();
                        ui.set_conn_label(format!("Ошибка подключения: {m}").into());
                        ui.set_host_label(format!("Ошибка подключения: {m}").into());
                        app.notify(&format!("Не удалось подключиться: {m}"), ERROR);
                    }
                }
            },
        );
        self.st.borrow_mut().jobs.push(h);
    }

    fn on_connected(self: &Rc<Self>, dbs: Vec<String>, version: String) {
        let ver = version.split(" on ").next().unwrap_or("").to_string();
        let db;
        {
            let mut s = self.st.borrow_mut();
            s.connected = true;
            s.server_version = ver.clone();
            db = s.current_db.clone();
        }
        self.set_databases(dbs);
        self.update_conn_label();
        self.load_completion_data();
        self.notify(&format!("Подключено: {db} ({ver})"), SUCCESS);
    }

    /// Учётные данные (логин, адрес) нигде не показываются: окно видно в записи экрана.
    pub fn update_conn_label(&self) {
        let s = self.st.borrow();
        let ver = s
            .server_version
            .strip_prefix("PostgreSQL")
            .map(str::trim_start)
            .unwrap_or(&s.server_version);
        let label = format!("{} · {}", s.current_db, ver);
        drop(s);
        let ui = self.ui();
        ui.set_host_label(label.into());
        ui.set_conn_label("".into());
    }

    /// Кнопка SYNC: при живом соединении — обновить список таблиц, иначе —
    /// переподключиться (исправление W2: из тупика после неудачи был выход
    /// только перезапуском).
    pub fn refresh_clicked(self: &Rc<Self>) {
        let connected = self.st.borrow().connected;
        if connected {
            self.load_tables();
        } else {
            self.connect();
        }
    }

    // ---------- вкладки ----------

    pub fn render_tabs(&self) {
        let s = self.st.borrow();
        let v: Vec<TabInfo> = s
            .tabs
            .iter()
            .map(|t| TabInfo {
                title: t.table.clone().into(),
                tip: format!("{}.{} @ {}", t.schema, t.table, t.database).into(),
            })
            .collect();
        let cur = s.active.map(|i| i as i32).unwrap_or(-1);
        let has = !s.tabs.is_empty();
        drop(s);
        self.tabs_model.set_vec(v);
        let ui = self.ui();
        ui.set_tab_current(cur);
        ui.set_has_tabs(has);
    }

    pub fn open_table(self: &Rc<Self>, database: &str, schema: &str, table: &str) {
        let existing = {
            let s = self.st.borrow();
            s.tabs
                .iter()
                .position(|t| t.database == database && t.schema == schema && t.table == table)
        };
        if let Some(i) = existing {
            // уже открыта — просто активируем (без перезагрузки, W11/S1)
            self.activate_tab(i);
            return;
        }
        let id;
        {
            let mut s = self.st.borrow_mut();
            id = s.next_tab_id;
            s.next_tab_id += 1;
            let grid = GridModel::new();
            grid.state.borrow_mut().source = Some((schema.into(), table.into()));
            s.tabs.push(Tab {
                id,
                database: database.into(),
                schema: schema.into(),
                table: table.into(),
                grid,
                meta: None,
                page: 1,
                order: None,
                filter_text: String::new(),
                search_text: String::new(),
                search_column: None,
                quick: None,
                total: 0,
                truncated: false,
                size_idx: DEFAULT_SIZE_INDEX,
                filter_edit: String::new(),
                search_edit: String::new(),
                search_cols: vec!["Все колонки".into()],
                search_col_idx: 0,
                lbl_search: String::new(),
                lbl_search_err: false,
                lbl_page: "—".into(),
                lbl_total: String::new(),
                prev_en: false,
                next_en: false,
                busy: false,
                seq: 0,
                cur_job: None,
                jobs: vec![],
            });
            s.active = Some(s.tabs.len() - 1);
        }
        self.render_tabs();
        self.render_panel();
        self.open_load(id);
    }

    pub fn activate_tab(self: &Rc<Self>, i: usize) {
        {
            let mut s = self.st.borrow_mut();
            if i >= s.tabs.len() {
                return;
            }
            s.active = Some(i);
        }
        self.render_tabs();
        self.render_panel();
    }

    pub fn close_tab(self: &Rc<Self>, idx: usize) {
        let id = match self.st.borrow().tabs.get(idx) {
            Some(t) => t.id,
            None => return,
        };
        self.confirm_discard(id, move |app| app.remove_tab(id));
    }

    fn remove_tab(self: &Rc<Self>, id: u64) {
        {
            let mut s = self.st.borrow_mut();
            let Some(i) = s.tabs.iter().position(|t| t.id == id) else {
                return;
            };
            // shutdown() панели ДО удаления
            let tab = s.tabs.remove(i);
            for j in tab.jobs.iter().chain(tab.cur_job.iter()) {
                j.cancel();
            }
            if s.search_timer_tab == Some(id) {
                s.search_timer_tab = None;
                self.search_timer.stop();
            }
            s.active = match s.active {
                _ if s.tabs.is_empty() => None,
                Some(a) if a > i => Some(a - 1),
                Some(a) if a == i => Some(i.min(s.tabs.len() - 1)),
                other => other,
            };
        }
        self.render_tabs();
        self.render_panel();
    }

    // ---------- консоль-складка ----------

    pub fn toggle_console(&self) {
        let ui = self.ui();
        ui.set_console_open(!ui.get_console_open());
        if ui.get_console_open() {
            ui.invoke_focus_editor();
        }
    }

    // ---------- диалоги-оверлеи ----------

    /// `feedback.confirm`: асинхронно; `then` вызывается только при согласии.
    pub fn ask_confirm(
        self: &Rc<Self>,
        title: &str,
        text: &str,
        yes: &str,
        destructive: bool,
        then: impl FnOnce(&Rc<App>) + 'static,
    ) {
        self.st.borrow_mut().confirm_cont = Some(Box::new(then));
        let ui = self.ui();
        ui.set_confirm_title(title.into());
        ui.set_confirm_text(text.into());
        ui.set_confirm_yes(yes.into());
        ui.set_confirm_destructive(destructive);
        ui.set_confirm_open(true);
    }

    pub fn confirm_result(self: &Rc<Self>, ok: bool) {
        self.ui().set_confirm_open(false);
        let cont = self.st.borrow_mut().confirm_cont.take();
        if ok {
            if let Some(c) = cont {
                c(self);
            }
        } else {
            // отказ: контролы возвращаются к применённому состоянию
            self.render_panel();
        }
    }

    pub fn ask_input(
        self: &Rc<Self>,
        title: &str,
        label: &str,
        then: impl FnOnce(&Rc<App>, String) + 'static,
    ) {
        self.st.borrow_mut().input_cont = Some(Box::new(then));
        let ui = self.ui();
        ui.set_input_title(title.into());
        ui.set_input_label(label.into());
        ui.set_input_value("".into());
        ui.set_input_open(true);
    }

    pub fn input_result(self: &Rc<Self>, ok: bool, text: String) {
        self.ui().set_input_open(false);
        let cont = self.st.borrow_mut().input_cont.take();
        if ok {
            if let Some(c) = cont {
                c(self, text);
            }
        }
    }

    pub fn show_menu(&self, ctx: MenuCtx, entries: Vec<MenuEntry>, x: f32, y: f32) {
        self.st.borrow_mut().menu = ctx;
        let ui = self.ui();
        ui.set_menu_items(ModelRc::new(VecModel::from(entries)));
        ui.set_menu_x(x);
        ui.set_menu_y(y);
        ui.set_menu_open(true);
    }

    pub fn menu_dismissed(&self) {
        self.ui().set_menu_open(false);
        self.st.borrow_mut().menu = MenuCtx::None;
    }

    pub fn menu_entry(text: &str, enabled: bool) -> MenuEntry {
        MenuEntry {
            text: text.into(),
            enabled,
            separator: false,
        }
    }
    pub fn menu_sep() -> MenuEntry {
        MenuEntry {
            text: "".into(),
            enabled: false,
            separator: true,
        }
    }

    pub fn clipboard(&self, text: &str) {
        match arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_string())) {
            Ok(()) => {}
            Err(e) => self.notify(&format!("Буфер обмена недоступен: {e}"), WARNING),
        }
    }

    // ---------- закрытие ----------

    /// `shutdown()`: отмена всех задач (параллельно, без ожидания — W4/P14).
    pub fn shutdown(&self) {
        let mut s = self.st.borrow_mut();
        s.closing = true;
        s.busy = 0;
        let mut all: Vec<JobHandle> = vec![];
        all.append(&mut s.jobs);
        all.append(&mut s.tables_jobs);
        all.append(&mut s.console_jobs);
        all.extend(s.console_job.take());
        for t in &mut s.tabs {
            all.append(&mut t.jobs);
            all.extend(t.cur_job.take());
        }
        drop(s);
        self.search_timer.stop();
        self.info_timer.stop();
        for j in all {
            j.cancel();
        }
    }

    /// Закрытие окна. Несохранённые правки спрашиваются (исправление W10).
    pub fn request_close(self: &Rc<Self>) -> slint::CloseRequestResponse {
        let dirty = self.st.borrow().tabs.iter().any(|t| t.grid.dirty());
        if !dirty {
            self.shutdown();
            return slint::CloseRequestResponse::HideWindow;
        }
        self.ask_confirm(
            "Несохранённые правки",
            "В открытых таблицах есть несохранённые изменения. Закрыть окно без сохранения?",
            "Закрыть",
            true,
            |app| {
                app.shutdown();
                let _ = app.ui().hide();
            },
        );
        slint::CloseRequestResponse::KeepWindowShown
    }
}

impl<'a> Conn<'a> {
    pub fn sess_version(&self) -> DbResult<String> {
        Ok(self.query("SELECT version()")?.rows[0][0].as_str())
    }
}
