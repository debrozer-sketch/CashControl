//! Подключения: профили, пароль, ключ хоста, менеджер соединений, избранное.

use std::rc::Rc;
use std::sync::Arc;

use slint::{ModelRc, VecModel};

use crate::app::*;
use crate::demo::DemoFs;
use crate::pane::{SortKey, TabState};
use crate::path;
use crate::profiles::*;
use crate::sftp::*;
use crate::vfs::*;
use crate::{MenuEntry, ProfileRow};

impl App {
    // ---------- источники ----------

    fn prompt(self: &Rc<Self>) -> crate::sftp::PromptFn {
        let app_id = self.id;
        Arc::new(move |q: HostKeyQuestion| {
            let (tx, rx) = std::sync::mpsc::channel();
            let sent = slint::invoke_from_event_loop(move || match app_by_id(app_id) {
                Some(a) => a.show_hostkey(q, tx),
                None => {
                    let _ = tx.send(PromptAnswer::Reject);
                }
            });
            if sent.is_err() {
                return PromptAnswer::Reject;
            }
            rx.recv().unwrap_or(PromptAnswer::Reject)
        })
    }

    fn show_hostkey(
        self: &Rc<Self>,
        q: HostKeyQuestion,
        tx: std::sync::mpsc::Sender<PromptAnswer>,
    ) {
        self.st.borrow_mut().hk_reply = Some(tx);
        let ui = self.ui();
        ui.set_hk_host(format!("{}:{}", q.host, q.port).into());
        ui.set_hk_algo(q.algorithm.clone().into());
        ui.set_hk_fp(q.fingerprint.clone().into());
        ui.set_hk_warning(
            match &q.changed_from {
                Some(old) => format!("Ключ сервера {}:{} отличается от сохранённого ({}). Это может быть подмена сервера. Подключайтесь, только если вы сами меняли ключ.", q.host, q.port, old),
                None => String::new(),
            }
            .into(),
        );
        ui.set_hk_open(true);
    }

    pub fn hk_decided(self: &Rc<Self>, d: i32) {
        self.ui().set_hk_open(false);
        let dec = match d {
            0 => PromptAnswer::Trust,
            1 => PromptAnswer::TrustOnce,
            _ => PromptAnswer::Reject,
        };
        if let Some(tx) = self.st.borrow_mut().hk_reply.take() {
            let _ = tx.send(dec);
        }
    }

    fn build_source(self: &Rc<Self>, prof: &Profile) -> (Source, Option<Arc<SftpFs>>) {
        match prof.kind {
            ProfileKind::Demo => {
                let seed = prof.host.bytes().fold(0i64, |a, b| a + b as i64) % 7;
                (DemoFs::cash_server(&prof.name, seed) as Source, None)
            }
            ProfileKind::Sftp => {
                let mut cfg = SftpConfig::new(&prof.host, prof.port, &prof.user);
                cfg.label = prof.name.clone();
                let fs = SftpFs::new(cfg, self.dir.join("known_hosts"), self.prompt());
                (fs.clone() as Source, Some(fs))
            }
        }
    }

    fn register_cont(&self, c: SrcCont) -> u64 {
        let mut s = self.st.borrow_mut();
        let id = s.next_req;
        s.next_req += 1;
        s.conn_conts.insert(id, c);
        id
    }

    /// Получить рабочий источник профиля (из кэша, с запросом пароля и т.д.).
    pub fn ensure_source(self: &Rc<Self>, pid: &str, last_err: Option<String>, then: SrcCont) {
        let cached = self.st.borrow().sources.get(pid).cloned();
        if let Some(s) = cached {
            then(self, Ok(s));
            return;
        }
        let Some(prof) = self.st.borrow().profiles.get(pid).cloned() else {
            then(self, Err("Профиль подключения не найден".into()));
            return;
        };
        if prof.kind == ProfileKind::Demo {
            let (src, _) = self.build_source(&prof);
            self.st
                .borrow_mut()
                .sources
                .insert(pid.to_string(), src.clone());
            then(self, Ok(src));
            return;
        }
        let req = self.register_cont(then);
        if prof.auth == AuthKind::Key {
            self.finish_conn(
                req,
                Err(
                    "Вход по ключу пока не поддерживается ядром подключения — используйте пароль"
                        .into(),
                ),
            );
            return;
        }
        if prof.auth == AuthKind::Password {
            let secret = self.st.borrow().secrets.get(pid);
            if secret.is_none() || last_err.is_some() {
                let label = format!("Пароль для {}@{}:{}", prof.user, prof.host, prof.port);
                let pid2 = pid.to_string();
                self.ask_password(
                    &format!("Подключение: {}", prof.name),
                    &label,
                    last_err.unwrap_or_default(),
                    move |app, ans| match ans {
                        None => app.finish_conn(req, Err("Подключение отменено".into())),
                        Some((pw, remember)) => {
                            if remember {
                                app.st.borrow().secrets.set(&pid2, Some(pw.clone()));
                            }
                            app.dial(req, &pid2, Some(pw));
                        }
                    },
                );
                return;
            }
            self.dial(req, pid, secret);
        } else {
            self.dial(req, pid, None);
        }
    }

    fn finish_conn(self: &Rc<Self>, req: u64, r: Result<Source, String>) {
        let c = self.st.borrow_mut().conn_conts.remove(&req);
        if let Some(c) = c {
            c(self, r);
        }
    }

    fn dial(self: &Rc<Self>, req: u64, pid: &str, password: Option<String>) {
        let Some(prof) = self.st.borrow().profiles.get(pid).cloned() else {
            self.finish_conn(req, Err("Профиль не найден".into()));
            return;
        };
        let (src, sftp) = self.build_source(&prof);
        let Some(fs) = sftp else {
            self.finish_conn(req, Ok(src));
            return;
        };
        self.set_status(&format!(
            "Подключение к {}@{}:{}…",
            prof.user, prof.host, prof.port
        ));
        let pid = pid.to_string();
        let had_password = password.is_some();
        let pw = password.unwrap_or_default();
        self.spawn_ui(
            async move { fs.connect(&pw).await },
            move |app, res| match res {
                Ok(()) => {
                    app.st.borrow_mut().sources.insert(pid.clone(), src.clone());
                    app.set_status(&format!("Подключено: {}", src.label()));
                    app.finish_conn(req, Ok(src));
                }
                Err(e) => {
                    app.set_status(&e.msg);
                    // неверный пароль — спросить снова с пояснением
                    if e.kind == ErrKind::Permission && had_password {
                        app.st.borrow().secrets.set(&pid, None);
                        let c = app.st.borrow_mut().conn_conts.remove(&req);
                        if let Some(c) = c {
                            app.ensure_source(&pid, Some(e.msg.clone()), c);
                        }
                    } else {
                        app.finish_conn(req, Err(e.msg));
                    }
                }
            },
        );
    }

    /// Соединение от хост-приложения: профиль по host+port+user
    /// (переиспользуется, если уже заведён), пароль — только в памяти.
    pub fn bootstrap_connect(self: &Rc<Self>, b: super::app::Bootstrap) {
        let zone = b.zone.min(1);
        {
            let mut s = self.st.borrow_mut();
            s.zones[zone].tabs.clear();
            s.zones[zone].active = 0;
        }
        let existing = {
            let s = self.st.borrow();
            s.profiles
                .list
                .iter()
                .find(|p| {
                    p.kind == ProfileKind::Sftp
                        && p.host == b.host
                        && p.port == b.port
                        && p.user == b.user
                })
                .map(|p| p.id.clone())
        };
        let pid = match existing {
            Some(id) => {
                // стартовый каталог от хоста важнее сохранённого в профиле
                if !b.start_dir.trim().is_empty() {
                    let mut s = self.st.borrow_mut();
                    if let Some(p) = s.profiles.list.iter_mut().find(|p| p.id == id) {
                        p.start_dir = b.start_dir.clone();
                    }
                }
                id
            }
            None => {
                let mut s = self.st.borrow_mut();
                let id = s.profiles.new_id(&b.host);
                s.profiles.upsert(Profile {
                    id: id.clone(),
                    name: b.host.clone(),
                    kind: ProfileKind::Sftp,
                    host: b.host,
                    port: b.port,
                    user: b.user,
                    auth: AuthKind::Password,
                    start_dir: b.start_dir.clone(),
                    ..Default::default()
                });
                id
            }
        };
        self.st.borrow().secrets.set(&pid, Some(b.password));
        self.open_profile(zone, &pid);
    }

    /// Открыть профиль в новой вкладке зоны.
    pub fn open_profile(self: &Rc<Self>, zone: usize, pid: &str) {
        let pid2 = pid.to_string();
        self.ensure_source(
            pid,
            None,
            Box::new(move |app, r| match r {
                Ok(src) => {
                    let start = app
                        .st
                        .borrow()
                        .profiles
                        .get(&pid2)
                        .map(|p| p.start_dir.clone())
                        .filter(|s| !s.trim().is_empty());
                    let id = app.open_tab(
                        zone,
                        src.clone(),
                        Some(pid2.clone()),
                        start.as_deref().unwrap_or("/"),
                    );
                    let src2 = src.clone();
                    // стартовый каталог: если его нет на цели — домашний
                    app.spawn_ui(
                        async move {
                            match start {
                                Some(sd) => match src2.list(&sd).await {
                                    Ok(_) => Ok(sd),
                                    Err(_) => src2.home().await,
                                },
                                None => src.home().await,
                            }
                        },
                        move |app, h| {
                            if let Ok(h) = h {
                                app.load_dir(id, &h, Hist::None, None);
                            }
                        },
                    );
                }
                Err(m) => app.notify(&m, ERROR),
            }),
        );
    }

    pub fn open_local(self: &Rc<Self>, zone: usize) {
        let local = self.st.borrow().local.clone();
        let id = self.open_tab(zone, local.clone(), None, "/");
        self.spawn_ui(async move { local.home().await }, move |app, h| {
            if let Ok(h) = h {
                app.load_dir(id, &h, Hist::None, None);
            }
        });
    }

    /// Вкладки удалённых источников из прошлой сессии: по очереди, без лавины запросов пароля.
    pub fn restore_remote_tabs(self: &Rc<Self>) {
        let next = {
            let mut s = self.st.borrow_mut();
            if s.pending_restore.is_empty() {
                None
            } else {
                Some(s.pending_restore.remove(0))
            }
        };
        let Some((zone, pos, st)) = next else {
            // всё восстановлено: возвращаем активные вкладки, если пользователь сам их не трогал
            let act = {
                let mut s = self.st.borrow_mut();
                let a = if s.user_tabbed {
                    None
                } else {
                    s.restore_active.take()
                };
                if let Some(a) = a {
                    for (z, n_active) in a.iter().enumerate() {
                        let n = s.zones[z].tabs.len();
                        s.zones[z].active = (*n_active).min(n.saturating_sub(1));
                    }
                }
                a
            };
            if act.is_some() {
                self.render_all();
            }
            return;
        };
        let Some(pid) = st.profile.clone() else {
            return;
        };
        if self.st.borrow().profiles.get(&pid).is_none() {
            self.restore_remote_tabs();
            return;
        }
        let pid_c = pid.clone();
        self.ensure_source(
            &pid,
            None,
            Box::new(move |app, r| {
                if let Ok(src) = r {
                    let id = app.new_tab_id();
                    let mut t = TabState::new(id, src, Some(pid_c.clone()), &st.path);
                    t.sort = SortKey::parse(&st.sort);
                    t.asc = st.asc;
                    t.show_hidden = st.show_hidden;
                    t.filter = st.filter.clone();
                    {
                        let mut s = app.st.borrow_mut();
                        let at = pos.min(s.zones[zone].tabs.len());
                        s.zones[zone].tabs.insert(at, t);
                        if s.zones[zone].tabs.len() == 1 {
                            s.zones[zone].active = 0;
                        }
                    }
                    app.load_dir(id, &st.path, Hist::None, None);
                    app.render_zone(zone);
                }
                app.restore_remote_tabs();
            }),
        );
    }

    // ---------- диалог пароля ----------

    pub fn ask_password(
        self: &Rc<Self>,
        title: &str,
        label: &str,
        error: String,
        then: impl FnOnce(&Rc<App>, Option<(String, bool)>) + 'static,
    ) {
        self.st.borrow_mut().pw_cont = Some(Box::new(then));
        let ui = self.ui();
        ui.set_pw_title(title.into());
        ui.set_pw_label(label.into());
        ui.set_pw_error(error.into());
        ui.set_pw_value("".into());
        ui.set_pw_remember(false);
        ui.set_pw_open(true);
    }

    pub fn pw_result(self: &Rc<Self>, ok: bool, text: String) {
        let ui = self.ui();
        ui.set_pw_open(false);
        let remember = ui.get_pw_remember();
        let c = self.st.borrow_mut().pw_cont.take();
        if let Some(c) = c {
            c(
                self,
                if ok && !text.is_empty() {
                    Some((text, remember))
                } else {
                    None
                },
            );
        }
        ui.invoke_focus_main();
    }

    // ---------- меню источника ----------

    pub fn connection_menu(self: &Rc<Self>, zone: usize, x: f32, y: f32) {
        let mut items = vec![ConnItem::Local];
        let mut entries = vec![MenuEntry {
            text: "Этот ПК".into(),
            hint: "".into(),
            enabled: true,
            separator: false,
            icon: 1,
        }];
        // Локальные диски (C:\, D:\, ...)
        for c in 'A'..='Z' {
            let win_drive = format!("{c}:\\");
            if std::path::Path::new(&win_drive).exists() {
                let p = format!("{c}:/");
                items.push(ConnItem::LocalPath(p));
                entries.push(MenuEntry {
                    text: format!("Диск {c}:").into(),
                    hint: "".into(),
                    enabled: true,
                    separator: false,
                    icon: 2,
                });
            }
        }
        // Быстрые папки пользователя
        if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
            for (dir, label) in [
                ("Desktop", "Рабочий стол"),
                ("Downloads", "Загрузки"),
                ("Documents", "Документы"),
            ] {
                let full = std::path::Path::new(&home).join(dir);
                if full.is_dir() {
                    let norm = full.to_string_lossy().replace('\\', "/");
                    items.push(ConnItem::LocalPath(norm));
                    entries.push(MenuEntry {
                        text: label.into(),
                        hint: "".into(),
                        enabled: true,
                        separator: false,
                        icon: 2,
                    });
                }
            }
        }
        entries.push(MenuEntry {
            text: "".into(),
            hint: "".into(),
            enabled: false,
            separator: true,
            ..Default::default()
        });
        {
            let s = self.st.borrow();
            for p in &s.profiles.list {
                items.push(ConnItem::Profile(p.id.clone()));
                let tag = if s.sources.contains_key(&p.id) {
                    "●"
                } else {
                    ""
                };
                entries.push(MenuEntry {
                    text: p.name.clone().into(),
                    hint: tag.into(),
                    enabled: true,
                    separator: false,
                    icon: 3,
                });
            }
        }
        entries.push(MenuEntry {
            text: "".into(),
            hint: "".into(),
            enabled: false,
            separator: true,
            ..Default::default()
        });
        items.push(ConnItem::Manage);
        entries.push(MenuEntry {
            text: "Подключения…".into(),
            hint: "Ctrl+N".into(),
            enabled: true,
            separator: false,
            icon: 4,
        });
        let remote = self.st.borrow().zones[zone]
            .current()
            .map(|t| t.source.kind() == SourceKind::Sftp)
            .unwrap_or(false);
        items.push(ConnItem::Disconnect);
        entries.push(MenuEntry {
            text: "Отключить текущий сервер".into(),
            hint: "".into(),
            enabled: remote,
            separator: false,
            icon: 5,
        });
        self.show_menu(MenuCtx::Conn { zone, items }, entries, x, y);
    }

    pub fn conn_menu_picked(self: &Rc<Self>, zone: usize, items: Vec<ConnItem>, i: usize) {
        match items.get(i) {
            Some(ConnItem::Local) => self.open_local(zone),
            Some(ConnItem::LocalPath(p)) => {
                let is_local = self.st.borrow().zones[zone]
                    .current()
                    .map(|t| t.source.kind() == SourceKind::Local)
                    .unwrap_or(false);
                if is_local {
                    self.navigate(zone, &p);
                } else {
                    let local = self.st.borrow().local.clone();
                    self.open_tab(zone, local, None, &p);
                }
            }
            Some(ConnItem::Profile(p)) => self.open_profile(zone, &p.clone()),
            Some(ConnItem::Manage) => self.show_connections(zone),
            Some(ConnItem::Disconnect) => self.disconnect(zone),
            None => {}
        }
    }

    pub fn disconnect(self: &Rc<Self>, zone: usize) {
        let Some(src) = self.st.borrow().zones[zone]
            .current()
            .map(|t| t.source.clone())
        else {
            return;
        };
        if src.kind() != SourceKind::Sftp {
            return;
        }
        let sid = src.id();
        self.st.borrow_mut().sources.retain(|_, v| v.id() != sid);
        let s2 = src.clone();
        self.rt.spawn(async move { s2.close().await });
        self.set_status(&format!("Отключено: {}", src.label()));
        self.notify(
            &format!(
                "Отключено: {}. Вкладки переподключатся при обращении.",
                src.label()
            ),
            INFO,
        );
    }

    // ---------- избранное ----------

    fn fav_key(&self, zone: usize) -> String {
        self.st.borrow().zones[zone]
            .current()
            .and_then(|t| t.profile.clone())
            .unwrap_or_else(|| "local".into())
    }

    fn save_favs(&self) {
        let s = self.st.borrow();
        if let Err(e) = write_json(&self.dir.join("favorites.json"), &s.favs) {
            log::warn!("избранное не сохранено: {e}");
        }
    }

    pub fn favorites_menu(self: &Rc<Self>, zone: usize, x: f32, y: f32) {
        let key = self.fav_key(zone);
        let paths = self.st.borrow().favs.get(&key).cloned().unwrap_or_default();
        let cur = self.st.borrow().zones[zone]
            .current()
            .map(|t| t.path.clone())
            .unwrap_or_default();
        let mut entries: Vec<MenuEntry> = paths
            .iter()
            .map(|p| MenuEntry {
                text: p.clone().into(),
                hint: "".into(),
                enabled: true,
                separator: false,
                ..Default::default()
            })
            .collect();
        if entries.is_empty() {
            entries.push(MenuEntry {
                text: "Нет избранных папок".into(),
                hint: "".into(),
                enabled: false,
                separator: false,
                ..Default::default()
            });
        }
        entries.push(MenuEntry {
            text: "".into(),
            hint: "".into(),
            enabled: false,
            separator: true,
            ..Default::default()
        });
        let has = paths.contains(&cur);
        entries.push(MenuEntry {
            text: "Добавить текущую папку".into(),
            hint: "Ctrl+D".into(),
            enabled: !has,
            separator: false,
            ..Default::default()
        });
        entries.push(MenuEntry {
            text: "Убрать текущую папку".into(),
            hint: "".into(),
            enabled: has,
            separator: false,
            ..Default::default()
        });
        self.show_menu(MenuCtx::Fav { zone, paths }, entries, x, y);
    }

    pub fn fav_menu_picked(self: &Rc<Self>, zone: usize, paths: Vec<String>, i: usize) {
        if i < paths.len() {
            self.set_active_zone(zone);
            self.navigate(zone, &paths[i]);
            return;
        }
        // после списка: [разделитель] добавить / убрать
        let base = if paths.is_empty() { 1 } else { paths.len() };
        let action = i.saturating_sub(base + 1);
        match action {
            0 => self.add_favorite(zone),
            1 => self.remove_favorite(zone),
            _ => {}
        }
    }

    pub fn add_favorite(self: &Rc<Self>, zone: usize) {
        let key = self.fav_key(zone);
        let Some(p) = self.st.borrow().zones[zone]
            .current()
            .map(|t| t.path.clone())
        else {
            return;
        };
        {
            let mut s = self.st.borrow_mut();
            let v = s.favs.entry(key).or_default();
            if !v.contains(&p) {
                v.push(p.clone());
            }
        }
        self.save_favs();
        self.notify(&format!("В избранное: {p}"), SUCCESS);
    }

    pub fn remove_favorite(self: &Rc<Self>, zone: usize) {
        let key = self.fav_key(zone);
        let Some(p) = self.st.borrow().zones[zone]
            .current()
            .map(|t| t.path.clone())
        else {
            return;
        };
        if let Some(v) = self.st.borrow_mut().favs.get_mut(&key) {
            v.retain(|x| *x != p);
        }
        self.save_favs();
        self.notify(&format!("Убрано из избранного: {p}"), INFO);
    }

    // ---------- менеджер подключений ----------

    fn profile_rows(&self) -> Vec<ProfileRow> {
        self.st
            .borrow()
            .profiles
            .list
            .iter()
            .map(|p| ProfileRow {
                id: p.id.clone().into(),
                name: p.name.clone().into(),
                desc: match p.kind {
                    ProfileKind::Demo => "демо-сервер в памяти".to_string(),
                    ProfileKind::Sftp => format!("{}@{}:{}", p.user, p.host, p.port),
                }
                .into(),
            })
            .collect()
    }

    pub fn show_connections(self: &Rc<Self>, zone: usize) {
        let ui = self.ui();
        ui.set_conn_profiles(ModelRc::new(VecModel::from(self.profile_rows())));
        ui.set_conn_zone(zone as i32);
        ui.set_conn_error("".into());
        let first = self.st.borrow().profiles.list.first().map(|p| p.id.clone());
        match first {
            Some(_) => self.conn_pick(0),
            None => self.conn_new(),
        }
        ui.set_conn_open(true);
    }

    pub fn conn_pick(self: &Rc<Self>, i: i32) {
        let p = self
            .st
            .borrow()
            .profiles
            .list
            .get(i.max(0) as usize)
            .cloned();
        let ui = self.ui();
        let Some(p) = p else { return };
        ui.set_conn_index(i);
        ui.set_conn_name(p.name.clone().into());
        ui.set_conn_host(p.host.clone().into());
        ui.set_conn_port(p.port.to_string().into());
        ui.set_conn_user(p.user.clone().into());
        ui.set_conn_auth(if p.auth == AuthKind::Key { 1 } else { 0 });
        ui.set_conn_key(p.key_path.clone().into());
        ui.set_conn_start(p.start_dir.clone().into());
        ui.set_conn_error("".into());
        self.st.borrow_mut().conn_selected = Some(p.id);
    }

    pub fn conn_new(self: &Rc<Self>) {
        let ui = self.ui();
        ui.set_conn_index(-1);
        ui.set_conn_name("Новое подключение".into());
        ui.set_conn_host("".into());
        ui.set_conn_port("22".into());
        ui.set_conn_user("".into());
        ui.set_conn_auth(0);
        ui.set_conn_key("".into());
        ui.set_conn_start("".into());
        ui.set_conn_error("".into());
        self.st.borrow_mut().conn_selected = None;
    }

    pub fn conn_remove(self: &Rc<Self>) {
        let Some(id) = self.st.borrow().conn_selected.clone() else {
            return;
        };
        let name = self
            .st
            .borrow()
            .profiles
            .get(&id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        self.ask_confirm(
            "Удалить подключение",
            &format!("Подключение «{name}» будет удалено (пароль не хранится). Продолжить?"),
            "Удалить",
            true,
            move |app| {
                app.st.borrow_mut().profiles.remove(&id);
                app.st.borrow_mut().sources.remove(&id);
                app.st.borrow().secrets.set(&id, None);
                let ui = app.ui();
                ui.set_conn_profiles(ModelRc::new(VecModel::from(app.profile_rows())));
                if app.st.borrow().profiles.list.is_empty() {
                    app.conn_new();
                } else {
                    app.conn_pick(0);
                }
            },
        );
    }

    fn form_profile(&self) -> Result<Profile, String> {
        let ui = self.ui();
        let name = ui.get_conn_name().trim().to_string();
        if name.is_empty() {
            return Err("Введите название подключения".into());
        }
        let host = ui.get_conn_host().trim().to_string();
        if host.is_empty() {
            return Err("Введите хост".into());
        }
        let port: u16 = ui
            .get_conn_port()
            .trim()
            .parse()
            .map_err(|_| "Порт — число от 1 до 65535".to_string())?;
        if port == 0 {
            return Err("Порт — число от 1 до 65535".into());
        }
        let user = ui.get_conn_user().trim().to_string();
        if user.is_empty() {
            return Err("Введите имя пользователя".into());
        }
        let auth = if ui.get_conn_auth() == 1 {
            AuthKind::Key
        } else {
            AuthKind::Password
        };
        let key = ui.get_conn_key().trim().to_string();
        if auth == AuthKind::Key && key.is_empty() {
            return Err("Укажите файл ключа".into());
        }
        let sel = self.st.borrow().conn_selected.clone();
        let existing = sel
            .as_ref()
            .and_then(|id| self.st.borrow().profiles.get(id).cloned());
        let id = match &existing {
            Some(p) => p.id.clone(),
            None => self.st.borrow().profiles.new_id(&name),
        };
        Ok(Profile {
            id,
            name,
            kind: ProfileKind::Sftp,
            host,
            port,
            user,
            auth,
            key_path: key,
            start_dir: ui.get_conn_start().trim().to_string(),
            favorites: existing.map(|p| p.favorites).unwrap_or_default(),
        })
    }

    pub fn conn_save(self: &Rc<Self>) -> Option<String> {
        let p = match self.form_profile() {
            Ok(p) => p,
            Err(e) => {
                self.ui().set_conn_error(e.into());
                return None;
            }
        };
        let id = p.id.clone();
        // параметры изменились — старое соединение больше не годится
        if self
            .st
            .borrow()
            .profiles
            .get(&id)
            .map(|o| o != &p)
            .unwrap_or(false)
        {
            self.st.borrow_mut().sources.remove(&id);
        }
        self.st.borrow_mut().profiles.upsert(p);
        self.st.borrow_mut().conn_selected = Some(id.clone());
        let ui = self.ui();
        ui.set_conn_profiles(ModelRc::new(VecModel::from(self.profile_rows())));
        let idx = self
            .st
            .borrow()
            .profiles
            .list
            .iter()
            .position(|x| x.id == id)
            .unwrap_or(0);
        ui.set_conn_index(idx as i32);
        ui.set_conn_error("".into());
        Some(id)
    }

    pub fn conn_connect(self: &Rc<Self>) {
        let ui = self.ui();
        let zone = ui.get_conn_zone().clamp(0, 1) as usize;
        // демо-профили редактированию не подлежат — подключаем как есть
        let sel = self.st.borrow().conn_selected.clone();
        let is_demo = sel
            .as_ref()
            .and_then(|id| {
                self.st
                    .borrow()
                    .profiles
                    .get(id)
                    .map(|p| p.kind == ProfileKind::Demo)
            })
            .unwrap_or(false);
        let id = if is_demo { sel } else { self.conn_save() };
        if let Some(id) = id {
            ui.set_conn_open(false);
            self.open_profile(zone, &id);
            ui.invoke_focus_main();
        }
    }

    pub fn conn_browse_key(self: &Rc<Self>) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title("Файл закрытого ключа")
            .pick_file()
        {
            self.ui()
                .set_conn_key(p.to_string_lossy().to_string().into());
        }
    }

    pub fn path_hint(p: &str) -> String {
        path::normalize(p)
    }
}
