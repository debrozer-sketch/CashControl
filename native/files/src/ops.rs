
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::app::*;
use crate::fmt;
use crate::pane::*;
use crate::path;
use crate::queue::*;
use crate::transfer::*;

pub fn enc_names() -> [&'static str; 5] {
    ["UTF-8", "UTF-8 BOM", "Windows-1251", "CP866", "KOI8-R"]
}

/// CashControl.exe с GUI-редактором: рядом с cc-files.exe (bin\) или на
/// уровень выше (корень установки).
fn find_cashcontrol_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let names: [&std::ffi::OsStr; 1] = if cfg!(windows) {
        ["CashControl.exe".as_ref()]
    } else {
        ["CashControl".as_ref()]
    };
    let mut candidates: Vec<PathBuf> = Vec::new();
    for name in names {
        candidates.push(dir.join(name));
        if let Some(parent) = dir.parent() {
            candidates.push(parent.join(name));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Наличие WebView2 Runtime (Evergreen): перебор стандартных путей
/// установки msedgewebview2.exe. Без рантайма окно редактора не откроется.
fn webview2_present() -> bool {
    if !cfg!(windows) {
        return true;
    }
    let bases = [
        r"C:\Program Files (x86)\Microsoft\EdgeWebView\Application",
        r"C:\Program Files\Microsoft\EdgeWebView\Application",
    ];
    for base in bases {
        let Ok(rd) = std::fs::read_dir(base) else {
            continue;
        };
        for e in rd.flatten() {
            if e.path().join("msedgewebview2.exe").is_file() {
                return true;
            }
        }
    }
    false
}

pub fn detect_encoding(bytes: &[u8]) -> usize {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        1
    } else if std::str::from_utf8(bytes).is_ok() {
        0
    } else {
        2
    }
}

pub fn decode_with_enc(bytes: &[u8], enc_idx: usize) -> (String, bool) {
    let body = if enc_idx == 1 && bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else {
        bytes
    };
    let enc = match enc_idx {
        0 | 1 => encoding_rs::UTF_8,
        2 => encoding_rs::WINDOWS_1251,
        3 => encoding_rs::IBM866,
        4 => encoding_rs::KOI8_R,
        _ => encoding_rs::UTF_8,
    };
    let (cow, _, _) = enc.decode(body);
    let raw = cow.into_owned();
    let is_crlf = raw.contains("\r\n");
    (raw.replace("\r\n", "\n"), is_crlf)
}

pub fn encode_with_enc(text: &str, enc_idx: usize, crlf: bool) -> Vec<u8> {
    let lf = text.replace("\r\n", "\n");
    let norm = if crlf { lf.replace('\n', "\r\n") } else { lf };
    let enc = match enc_idx {
        0 | 1 => encoding_rs::UTF_8,
        2 => encoding_rs::WINDOWS_1251,
        3 => encoding_rs::IBM866,
        4 => encoding_rs::KOI8_R,
        _ => encoding_rs::UTF_8,
    };
    let (cow, _, _) = enc.encode(&norm);
    if enc_idx == 1 {
        let mut out = Vec::with_capacity(3 + cow.len());
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        out.extend_from_slice(&cow);
        out
    } else {
        cow.into_owned()
    }
}

async fn write_all_bytes(
    src: &dyn crate::vfs::FsSource,
    path: &str,
    bytes: &[u8],
) -> crate::vfs::FsResult<()> {
    use tokio::io::AsyncWriteExt;
    let mut w = src.open_write(path, 0, true).await?;
    w.write_all(bytes)
        .await
        .map_err(|e| crate::vfs::FsError::other(e.to_string()))?;
    w.shutdown()
        .await
        .map_err(|e| crate::vfs::FsError::other(e.to_string()))?;
    Ok(())
}
use crate::vfs::*;
use crate::{JobRow, MenuEntry};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RowAct {
    Open,
    OpenNewTab,
    OpenOtherZone,
    Up,
    View,
    Edit,
    Copy,
    Move,
    Rename,
    Delete,
    Props,
    Size,
    CopyPath,
    CopyName,
}

fn row_actions(is_dir: bool, is_up: bool) -> Vec<Option<(RowAct, &'static str, &'static str)>> {
    use RowAct::*;
    if is_up {
        return vec![Some((Up, "На уровень выше", "Backspace"))];
    }
    let mut v: Vec<Option<(RowAct, &'static str, &'static str)>> = vec![];
    if is_dir {
        v.push(Some((Open, "Открыть", "Enter")));
        v.push(Some((OpenNewTab, "Открыть в новой вкладке", "")));
        v.push(Some((OpenOtherZone, "Открыть во второй зоне", "")));
        v.push(Some((Size, "Вычислить размер", "Ctrl+Space")));
    } else {
        v.push(Some((Edit, "Править во внешней программе", "F4")));
        v.push(Some((View, "Просмотр", "F3")));
    }
    v.push(None);
    v.push(Some((Copy, "Копировать в другую зону…", "F5")));
    v.push(Some((Move, "Переместить в другую зону…", "F6")));
    v.push(Some((Rename, "Переименовать", "F2")));
    v.push(Some((Delete, "Удалить", "F8")));
    v.push(None);
    v.push(Some((CopyPath, "Копировать путь", "Ctrl+Shift+C")));
    v.push(Some((CopyName, "Копировать имя", "")));
    v.push(Some((Props, "Свойства", "F9")));
    v
}

const TAB_ACTS: [Option<&str>; 6] = [
    Some("Дублировать вкладку"),
    Some("Закрыть вкладку"),
    Some("Закрыть остальные"),
    Some("Закрыть вкладки справа"),
    None,
    Some("Перенести в другую зону"),
];

fn policy_from(i: i32) -> ConflictPolicy {
    match i {
        1 => ConflictPolicy::Overwrite,
        2 => ConflictPolicy::Skip,
        3 => ConflictPolicy::IfNewer,
        4 => ConflictPolicy::KeepBoth,
        _ => ConflictPolicy::Ask,
    }
}

pub fn decode_text(bytes: &[u8]) -> (String, &'static str) {
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.to_string(), "UTF-8"),
        Err(e) if e.valid_up_to() + 4 > bytes.len() && e.error_len().is_none() => {
                        (
                String::from_utf8_lossy(&bytes[..e.valid_up_to()]).to_string(),
                "UTF-8",
            )
        }
        Err(_) => {
            let (s, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
            (s.to_string(), "Windows-1251")
        }
    }
}

pub fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (i, chunk) in bytes.chunks(16).enumerate() {
        out.push_str(&format!("{:08x}  ", i * 16));
        for j in 0..16 {
            match chunk.get(j) {
                Some(b) => out.push_str(&format!("{b:02x} ")),
                None => out.push_str("   "),
            }
            if j == 7 {
                out.push(' ');
            }
        }
        out.push(' ');
        for b in chunk {
            out.push(if (0x20..0x7f).contains(b) {
                *b as char
            } else {
                '.'
            });
        }
        out.push('\n');
    }
    out
}

impl App {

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
        let ui = self.ui();
        ui.set_confirm_open(false);
        let c = self.st.borrow_mut().confirm_cont.take();
        if ok {
            if let Some(c) = c {
                c(self);
            }
        }
        ui.invoke_focus_main();
    }

    pub fn ask_input(
        self: &Rc<Self>,
        title: &str,
        label: &str,
        initial: &str,
        ok: &str,
        validate: Option<crate::app::InputValidator>,
        then: impl FnOnce(&Rc<App>, String) + 'static,
    ) {
        {
            let mut s = self.st.borrow_mut();
            s.input_cont = Some(Box::new(then));
            s.input_validate = validate;
        }
        let ui = self.ui();
        ui.set_input_title(title.into());
        ui.set_input_label(label.into());
        ui.set_input_value(initial.into());
        ui.set_input_ok(ok.into());
        ui.set_input_error("".into());
        ui.set_input_open(true);
    }

    pub fn input_result(self: &Rc<Self>, ok: bool, text: String) {
        let ui = self.ui();
        if ok {
            let verdict = self.st.borrow().input_validate.as_ref().map(|v| v(&text));
            if let Some(Err(e)) = verdict {
                ui.set_input_error(e.into());
                return;
            }
        }
        ui.set_input_open(false);
        let c = self.st.borrow_mut().input_cont.take();
        self.st.borrow_mut().input_validate = None;
        if ok {
            if let Some(c) = c {
                c(self, text);
            }
        }
        ui.invoke_focus_main();
    }

    fn ask_copy(
        self: &Rc<Self>,
        title: &str,
        summary: &str,
        ok: &str,
        dest: &str,
        then: impl FnOnce(&Rc<App>, String, i32) + 'static,
    ) {
        self.st.borrow_mut().copy_cont = Some(Box::new(then));
        let ui = self.ui();
        ui.set_copy_title(title.into());
        ui.set_copy_summary(summary.into());
        ui.set_copy_ok(ok.into());
        ui.set_copy_dest(dest.into());
        ui.set_copy_policy(0);
        ui.set_copy_error("".into());
        ui.set_copy_open(true);
    }

    pub fn copy_result(self: &Rc<Self>, ok: bool) {
        let ui = self.ui();
        if ok && ui.get_copy_dest().trim().is_empty() {
            ui.set_copy_error("Укажите папку назначения".into());
            return;
        }
        ui.set_copy_open(false);
        let dest = ui.get_copy_dest().to_string();
        let policy = ui.get_copy_policy();
        let c = self.st.borrow_mut().copy_cont.take();
        if ok {
            if let Some(c) = c {
                c(self, dest, policy);
            }
        }
        ui.invoke_focus_main();
    }

    pub fn dialog_open(&self) -> bool {
        let ui = self.ui();
        ui.get_confirm_open()
            || ui.get_input_open()
            || ui.get_copy_open()
            || ui.get_conflict_open()
            || ui.get_pw_open()
            || ui.get_hk_open()
            || ui.get_view_open()
            || ui.get_props_open()
            || ui.get_conn_open()
            || ui.get_menu_open()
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
        self.ui().invoke_focus_main();
    }

    pub fn row_context(self: &Rc<Self>, zone: usize, row: usize, x: f32, y: f32) {
        self.set_active_zone(zone);
                let (is_dir, is_up) = {
            let mut s = self.st.borrow_mut();
            let Some(t) = s.zones[zone].current_mut() else {
                return;
            };
            let name = t.row_name(row).map(String::from);
            if let Some(n) = &name {
                if !t.selected.contains(n) {
                    t.click(row, false, false);
                } else {
                    t.set_cursor_index(row);
                }
            }
            (
                t.row_entry(row).map(|e| e.is_dir()).unwrap_or(false),
                t.has_parent() && row == 0,
            )
        };
        self.render_flags(zone);
        let entries: Vec<MenuEntry> = row_actions(is_dir, is_up)
            .into_iter()
            .map(|a| match a {
                Some((_, t, h)) => MenuEntry {
                    text: t.into(),
                    hint: h.into(),
                    enabled: true,
                    separator: false,
                    ..Default::default()
                },
                None => MenuEntry {
                    text: "".into(),
                    hint: "".into(),
                    enabled: false,
                    separator: true,
                    ..Default::default()
                },
            })
            .collect();
        self.show_menu(MenuCtx::Row { zone, row }, entries, x, y);
    }

    pub fn tab_menu(self: &Rc<Self>, zone: usize, idx: usize, x: f32, y: f32) {
        let entries: Vec<MenuEntry> = TAB_ACTS
            .iter()
            .map(|a| match a {
                Some(t) => MenuEntry {
                    text: (*t).into(),
                    hint: "".into(),
                    enabled: true,
                    separator: false,
                    ..Default::default()
                },
                None => MenuEntry {
                    text: "".into(),
                    hint: "".into(),
                    enabled: false,
                    separator: true,
                    ..Default::default()
                },
            })
            .collect();
        self.show_menu(MenuCtx::Tab { zone, idx }, entries, x, y);
    }

    pub fn menu_picked(self: &Rc<Self>, i: usize) {
        let ctx = std::mem::replace(&mut self.st.borrow_mut().menu, MenuCtx::None);
        self.ui().set_menu_open(false);
        match ctx {
            MenuCtx::Row { zone, row } => {
                let (is_dir, is_up) = {
                    let s = self.st.borrow();
                    match s.zones[zone].current() {
                        Some(t) => (
                            t.row_entry(row).map(|e| e.is_dir()).unwrap_or(false),
                            t.has_parent() && row == 0,
                        ),
                        None => return,
                    }
                };
                if let Some(Some((act, _, _))) = row_actions(is_dir, is_up).get(i) {
                    self.run_row_act(zone, row, *act);
                }
            }
            MenuCtx::Tab { zone, idx } => match i {
                0 => self.tab_duplicate(zone, idx),
                1 => self.tab_close(zone, idx),
                2 => {
                    let n = self.st.borrow().zones[zone].tabs.len();
                    for j in (0..n).rev() {
                        if j != idx {
                            self.tab_close(zone, j);
                        }
                    }
                }
                3 => {
                    let n = self.st.borrow().zones[zone].tabs.len();
                    for j in ((idx + 1)..n).rev() {
                        self.tab_close(zone, j);
                    }
                }
                5 => self.tab_to_other_zone(zone, idx),
                _ => {}
            },
            MenuCtx::Conn { zone, items } => self.conn_menu_picked(zone, items, i),
            MenuCtx::Fav { zone, paths } => self.fav_menu_picked(zone, paths, i),
            MenuCtx::EditorFont => {
                use crate::editor::EditorFontKind;
                let kind = match i {
                    0 => EditorFontKind::CourierNew,
                    1 => EditorFontKind::Consolas,
                    _ => EditorFontKind::Lucida,
                };
                {
                    let mut s = self.st.borrow_mut();
                    s.editor.font_kind = kind;
                    s.editor.reload_font();
                }
                self.ui().set_view_font_label(kind.label().into());
                self.redraw_editor();
            }
            MenuCtx::None => {}
        }
        self.ui().invoke_focus_main();
    }

    fn run_row_act(self: &Rc<Self>, zone: usize, row: usize, act: RowAct) {
        match act {
            RowAct::Open => self.open_cursor(zone),
            RowAct::Up => self.go_up(zone),
            RowAct::OpenNewTab | RowAct::OpenOtherZone => {
                let info = {
                    let s = self.st.borrow();
                    s.zones[zone].current().and_then(|t| {
                        t.row_entry(row).map(|e| {
                            (
                                t.source.clone(),
                                t.profile.clone(),
                                path::join(&t.path, &e.name),
                            )
                        })
                    })
                };
                if let Some((src, prof, p)) = info {
                    let target = if act == RowAct::OpenNewTab {
                        zone
                    } else {
                        1 - zone
                    };
                    self.open_tab(target, src, prof, &p);
                }
            }
            RowAct::View => self.op_view(zone),
            RowAct::Edit => self.op_edit(zone),
            RowAct::Copy => self.op_copy_move(false),
            RowAct::Move => self.op_copy_move(true),
            RowAct::Rename => self.op_rename(zone),
            RowAct::Delete => self.op_delete(zone),
            RowAct::Props => self.op_props(zone),
            RowAct::Size => self.op_calc_size(zone),
            RowAct::CopyPath => self.copy_path(zone, true),
            RowAct::CopyName => self.copy_path(zone, false),
        }
    }

    pub fn copy_path(self: &Rc<Self>, zone: usize, full: bool) {
        let text = {
            let s = self.st.borrow();
            let Some(t) = s.zones[zone].current() else {
                return;
            };
            match t.cursor_entry() {
                Some(e) => {
                    if full {
                        path::join(&t.path, &e.name)
                    } else {
                        e.name.clone()
                    }
                }
                None => t.path.clone(),
            }
        };
        match arboard::Clipboard::new().and_then(|mut c| c.set_text(text.clone())) {
            Ok(()) => self.notify(&format!("Скопировано: {text}"), SUCCESS),
            Err(e) => self.notify(&format!("Буфер обмена недоступен: {e}"), WARNING),
        }
    }


    pub fn targets(&self, zone: usize) -> Vec<(String, Entry)> {
        let s = self.st.borrow();
        match s.zones[zone].current() {
            Some(t) => t
                .targets()
                .into_iter()
                .map(|e| (path::join(&t.path, &e.name), e))
                .collect(),
            None => vec![],
        }
    }

    pub fn open_cursor(self: &Rc<Self>, zone: usize) {
        let info = {
            let s = self.st.borrow();
            let Some(t) = s.zones[zone].current() else {
                return;
            };
            let i = t.cursor_index();
            (t.has_parent() && i == 0, t.cursor_entry().cloned())
        };
        match info {
            (true, _) => self.go_up(zone),
            (false, Some(e)) if e.is_dir() => {
                let name = e.name.clone();
                self.with_cur(zone, |t| t.quick.clear());
                self.navigate(zone, &name);
            }
            (false, Some(_)) => self.op_edit(zone),
            _ => {}
        }
    }


    pub fn op_mkdir(self: &Rc<Self>, zone: usize) {
        let Some((src, base, tab_id)) = self.st.borrow().zones[zone]
            .current()
            .map(|t| (t.source.clone(), t.path.clone(), t.id))
        else {
            return;
        };
        if base == "/" && src.kind() == SourceKind::Local && cfg!(windows) {
            self.notify("Здесь нельзя создавать папки: выберите диск", WARNING);
            return;
        }
        self.ask_input(
            "Новая папка",
            "Имя папки:",
            "",
            "Создать",
            Some(Box::new(path::validate_name)),
            move |app, name| {
                let name = name.trim().to_string();
                let target = path::join(&base, &name);
                let (s2, n2) = (src.clone(), name.clone());
                app.spawn_ui(
                    async move { s2.mkdir(&target).await },
                    move |app, r| match r {
                        Ok(()) => {
                            app.refresh_after_change(tab_id, Some(n2));
                            app.set_status(&format!("Создана папка «{name}»"));
                        }
                        Err(e) => app.notify(&e.msg, ERROR),
                    },
                );
            },
        );
    }

        pub fn refresh_after_change(self: &Rc<Self>, tab_id: u64, focus: Option<String>) {
        let Some((zone, _)) = self.find_tab(tab_id) else {
            return;
        };
        let (sid, p) = {
            let s = self.st.borrow();
            let t = s.zones[zone].current().unwrap();
            (t.source.id(), t.path.clone())
        };
        if let Some(id) = self.cur_id(zone) {
            self.load_dir(id, &p, Hist::None, focus);
        }
        let other = 1 - zone;
        let same = self.st.borrow().zones[other]
            .current()
            .map(|t| t.source.id() == sid && t.path == p)
            .unwrap_or(false);
        if same {
            self.refresh(other);
        }
    }

    pub fn op_rename(self: &Rc<Self>, zone: usize) {
        let info = {
            let s = self.st.borrow();
            let Some(t) = s.zones[zone].current() else {
                return;
            };
            t.cursor_entry()
                .map(|e| (t.source.clone(), t.path.clone(), t.id, e.name.clone()))
        };
        let Some((src, base, tab_id, old)) = info else {
            return;
        };
        let old2 = old.clone();
        self.ask_input(
            "Переименовать",
            &format!("Новое имя для «{old}»:"),
            &old,
            "Переименовать",
            Some(Box::new(path::validate_name)),
            move |app, new| {
                let new = new.trim().to_string();
                if new == old2 {
                    return;
                }
                let (from, to) = (path::join(&base, &old2), path::join(&base, &new));
                let s2 = src.clone();
                let n2 = new.clone();
                app.spawn_ui(
                    async move {
                                                if s2.stat(&to).await.is_ok() {
                            return Err(FsError::new(
                                ErrKind::Exists,
                                format!("«{n2}» уже существует"),
                            ));
                        }
                        s2.rename(&from, &to).await
                    },
                    move |app, r| match r {
                        Ok(()) => app.refresh_after_change(tab_id, Some(new)),
                        Err(e) => app.notify(&e.msg, ERROR),
                    },
                );
            },
        );
    }


    pub fn op_delete(self: &Rc<Self>, zone: usize) {
        let targets = self.targets(zone);
        if targets.is_empty() {
            self.notify("Нечего удалять", INFO);
            return;
        }
        let Some(src) = self.st.borrow().zones[zone]
            .current()
            .map(|t| t.source.clone())
        else {
            return;
        };
        let names: Vec<String> = targets
            .iter()
            .take(6)
            .map(|(_, e)| format!("  • {}{}", e.name, if e.is_dir() { "/" } else { "" }))
            .collect();
        let more = if targets.len() > 6 {
            format!("\n  … и ещё {}", targets.len() - 6)
        } else {
            String::new()
        };
        let text = format!(
            "Удалить {} на «{}»?\n\n{}{}\n\nДействие необратимо.",
            fmt::plural(targets.len(), "объект", "объекта", "объектов"),
            src.label(),
            names.join("\n"),
            more
        );
        self.ask_confirm(
            "Удаление",
            &text,
            "Удалить",
            true,
            move |app| {
                let title = if targets.len() == 1 {
                    format!("Удаление: {}", targets[0].1.name)
                } else {
                    format!(
                        "Удаление: {}",
                        fmt::plural(targets.len(), "объект", "объекта", "объектов")
                    )
                };
                app.enqueue(JobSpec {
                    kind: JobKind::Delete,
                    src: src.clone(),
                    dst: None,
                    roots: targets,
                    dst_dir: String::new(),
                    policy: ConflictPolicy::Ask,
                    title,
                });
            },
        );
    }


    pub fn op_copy_move(self: &Rc<Self>, move_mode: bool) {
        let zone = self.active_zone();
        let targets = self.targets(zone);
        if targets.is_empty() {
            self.notify("Выберите файлы или папки", INFO);
            return;
        }
        let cur = self.st.borrow().zones[zone]
            .current()
            .map(|t| (t.source.clone(), t.path.clone(), t.source.label()));
        let Some((src, src_path, src_label)) = cur else {
            return;
        };
        let other = 1 - zone;
        let oth = self.st.borrow().zones[other]
            .current()
            .map(|t| (t.source.clone(), t.path.clone()));
        let (dst, dst_path) = oth.unwrap_or_else(|| (src.clone(), src_path.clone()));
        let bytes: u64 = targets.iter().map(|(_, e)| e.size).sum();
        let what = if targets.len() == 1 {
            format!("«{}»", targets[0].1.name)
        } else {
            fmt::plural(targets.len(), "объект", "объекта", "объектов")
        };
        let verb = if move_mode {
            "Перенести"
        } else {
            "Копировать"
        };
        let summary = format!(
            "{verb} {what} ({}) из «{src_label}: {src_path}» в:",
            fmt::size(bytes)
        );
        let dst2 = dst.clone();
        let dst_label = dst.label();
        let dpath = dst_path.clone();
        self.ask_copy(verb, &summary, verb, &dst_path, move |app, dest, pol| {
            let dest_dir = path::join(&dpath, dest.trim());
                        if move_mode && src.id() == dst2.id() && dest_dir == path::normalize(&src_path) {
                app.notify("Источник и назначение совпадают", WARNING);
                return;
            }
            let s2 = dst2.clone();
            let d2 = dest_dir.clone();
            app.spawn_ui(
                async move {
                    match s2.stat(&d2).await {
                        Ok(e) if !e.is_dir() => {
                            Err(FsError::other(format!("«{d2}» — файл, а не папка")))
                        }
                        Ok(_) => Ok(()),
                        Err(e) if e.kind == ErrKind::NotFound => s2.mkdir(&d2).await,
                        Err(e) => Err(e),
                    }
                },
                move |app, r| match r {
                    Err(e) => app.notify(&format!("Папка назначения недоступна: {}", e.msg), ERROR),
                    Ok(()) => {
                        let title = format!(
                            "{}: {} → {}",
                            if move_mode {
                                "Перенос"
                            } else {
                                "Копирование"
                            },
                            if targets.len() == 1 {
                                targets[0].1.name.clone()
                            } else {
                                fmt::plural(targets.len(), "объект", "объекта", "объектов")
                            },
                            dst_label
                        );
                        app.enqueue(JobSpec {
                            kind: if move_mode {
                                JobKind::Move
                            } else {
                                JobKind::Copy
                            },
                            src: src.clone(),
                            dst: Some(dst2.clone()),
                            roots: targets,
                            dst_dir: dest_dir,
                            policy: policy_from(pol),
                            title,
                        });
                    }
                },
            );
        });
    }

        pub fn drag_label(&self, zone: usize) -> String {
        let targets = self.targets(zone);
        if targets.is_empty() {
            return String::new();
        }
        if targets.len() == 1 {
            targets[0].1.name.clone()
        } else {
            fmt::plural(targets.len(), "объект", "объекта", "объектов")
        }
    }

            pub fn drag_drop(self: &Rc<Self>, src_zone: usize, dst_zone: usize) {
        if src_zone == dst_zone {
            return;
        }
        let targets = self.targets(src_zone);
        if targets.is_empty() {
            return;
        }
        let cur = self.st.borrow().zones[src_zone]
            .current()
            .map(|t| (t.source.clone(), t.path.clone(), t.source.label()));
        let Some((src, src_path, _src_label)) = cur else {
            return;
        };
        let Some((dst, dst_path)) = self.st.borrow().zones[dst_zone]
            .current()
            .map(|t| (t.source.clone(), t.path.clone()))
        else {
            return;
        };
        if src.id() == dst.id() && path::normalize(&src_path) == path::normalize(&dst_path) {
            self.notify("Источник и назначение совпадают", WARNING);
            return;
        }
        let bytes: u64 = targets.iter().map(|(_, e)| e.size).sum();
        let what = if targets.len() == 1 {
            format!("«{}»", targets[0].1.name)
        } else {
            fmt::plural(targets.len(), "объект", "объекта", "объектов")
        };
        let dst_label = dst.label();
        let title = format!(
            "Копирование (DnD): {} → {}",
            what,
            dst_label
        );
        self.notify(
            &format!("Копирование {what} в «{dst_label}: {dst_path}» ({})", fmt::size(bytes)),
            INFO,
        );
        self.enqueue(JobSpec {
            kind: JobKind::Copy,
            src,
            dst: Some(dst),
            roots: targets,
            dst_dir: dst_path,
            policy: ConflictPolicy::Ask,
            title,
        });
    }

    pub fn enqueue(self: &Rc<Self>, spec: JobSpec) {
        let ids = (
            spec.src.id(),
            spec.dst
                .as_ref()
                .map(|d| d.id())
                .unwrap_or_else(|| spec.src.id()),
        );
        let id = self.queue.enqueue(spec);
        self.st.borrow_mut().job_ids.insert(id, ids);
        self.ui().set_queue_open(true);
    }


    pub fn on_queue_event(self: &Rc<Self>, ev: QueueEvent) {
        match ev {
            QueueEvent::Changed(s) => self.upsert_job(s),
            QueueEvent::Finished(s, _out) => {
                let (title, state, errors) = (s.title.clone(), s.state, s.errors.clone());
                let ids = self.st.borrow().job_ids.get(&s.id).cloned();
                self.upsert_job(s);
                match state {
                    JobState::Done => self.notify(&format!("Готово: {title}"), SUCCESS),
                    JobState::DoneWithErrors => self.notify(
                        &format!("Завершено с ошибками ({}): {title}", errors.len()),
                        WARNING,
                    ),
                    JobState::Failed => self.notify(
                        &format!("Ошибка: {}", errors.first().cloned().unwrap_or_default()),
                        ERROR,
                    ),
                    JobState::Cancelled => self.notify(&format!("Отменено: {title}"), INFO),
                    _ => {}
                }
                if let Some((a, b)) = ids {
                    self.refresh_sources(&[a, b]);
                }
            }
            QueueEvent::Conflict {
                conflict, ticket, ..
            } => {
                self.st.borrow_mut().conflicts.push_back((conflict, ticket));
                self.show_next_conflict();
            }
        }
    }

    fn upsert_job(&self, s: JobSnapshot) {
        {
            let mut st = self.st.borrow_mut();
            match st.jobs.iter_mut().find(|j| j.id == s.id) {
                Some(j) => *j = s,
                None => st.jobs.push(s),
            }
        }
        let rows: Vec<JobRow> = self
            .st
            .borrow()
            .jobs
            .iter()
            .rev()
            .map(|j| {
                let p = &j.progress;
                let sub = match j.state {
                    JobState::Running | JobState::Paused => format!(
                        "{} · {}/{} · {}/{}",
                        p.current,
                        p.files_done,
                        p.files_total,
                        fmt::size(p.bytes_done),
                        fmt::size(p.bytes_total)
                    ),
                    JobState::Queued => "ожидает очереди".into(),
                    JobState::Done => format!(
                        "{} · {}",
                        fmt::plural(p.files_done, "элемент", "элемента", "элементов"),
                        fmt::size(p.bytes_total)
                    ),
                    JobState::Cancelled => "отменено пользователем".into(),
                    JobState::DoneWithErrors | JobState::Failed => {
                        let first = j.errors.first().cloned().unwrap_or_default();
                        if j.errors.len() > 1 {
                            format!("{first} (+{} ошибок)", j.errors.len() - 1)
                        } else {
                            first
                        }
                    }
                };
                JobRow {
                    id: j.id as i32,
                    title: j.title.clone().into(),
                    sub: sub.into(),
                    state: match j.state {
                        JobState::Queued => 0,
                        JobState::Running => 1,
                        JobState::Paused => 2,
                        JobState::Done => 3,
                        JobState::DoneWithErrors => 4,
                        JobState::Failed => 5,
                        JobState::Cancelled => 6,
                    },
                    percent: p.percent(),
                    speed: fmt::speed(p.speed).into(),
                    eta: fmt::eta(p.eta).into(),
                }
            })
            .collect();
        self.jobs_model.set_vec(rows);
        let active = self
            .st
            .borrow()
            .jobs
            .iter()
            .filter(|j| !j.state.is_finished())
            .count();
        let ui = self.ui();
        ui.set_has_active_jobs(active > 0);
        ui.set_queue_text(
            if active > 0 {
                format!("Очередь · {active}")
            } else {
                "Очередь".to_string()
            }
            .into(),
        );
    }

    pub fn job_pause(&self, id: i32) {
        self.queue.pause(id as u64);
    }
    pub fn job_resume(&self, id: i32) {
        self.queue.resume(id as u64);
    }
    pub fn job_cancel(&self, id: i32) {
        self.queue.cancel(id as u64);
    }
    pub fn queue_clear(&self) {
        self.queue.clear_finished();
        self.st.borrow_mut().jobs.retain(|j| !j.state.is_finished());
        let keep: Vec<JobSnapshot> = self.st.borrow().jobs.clone();
        let _ = keep;
        let ids: Vec<i32> = self.st.borrow().jobs.iter().map(|j| j.id as i32).collect();
        let n = self.jobs_model.row_count();
        for i in (0..n).rev() {
            if let Some(r) = self.jobs_model.row_data(i) {
                if !ids.contains(&r.id) {
                    self.jobs_model.remove(i);
                }
            }
        }
    }
    pub fn queue_cancel_all(&self) {
        self.queue.cancel_all();
    }


    fn show_next_conflict(self: &Rc<Self>) {
        let ui = self.ui();
        if ui.get_conflict_open() {
            return;
        }
        let next = self.st.borrow().conflicts.front().map(|(c, _)| c.clone());
        if let Some(c) = next {
            let info = |e: &Entry| format!("{} · {}", fmt::size(e.size), fmt::datetime(e.modified));
            ui.set_conflict_name(c.path.clone().into());
            ui.set_conflict_src(info(&c.src).into());
            ui.set_conflict_dst(info(&c.dst).into());
            ui.set_conflict_all(false);
            ui.set_conflict_open(true);
        }
    }

    pub fn conflict_decided(self: &Rc<Self>, d: i32, all: bool) {
        let ui = self.ui();
        ui.set_conflict_open(false);
        let head = self.st.borrow_mut().conflicts.pop_front();
        if let Some((_, ticket)) = head {
            ticket.answer(
                match d {
                    0 => Decision::Overwrite,
                    1 => Decision::Skip,
                    2 => Decision::KeepBoth,
                    _ => Decision::Cancel,
                },
                all,
            );
        }
        self.show_next_conflict();
        ui.invoke_focus_main();
    }


    pub fn op_calc_size(self: &Rc<Self>, zone: usize) {
        let Some((tab_id, src)) = self.st.borrow().zones[zone]
            .current()
            .map(|t| (t.id, t.source.clone()))
        else {
            return;
        };
        let dirs: Vec<(String, String)> = self
            .targets(zone)
            .into_iter()
            .filter(|(_, e)| e.is_dir())
            .map(|(p, e)| (p, e.name))
            .collect();
        if dirs.is_empty() {
            self.notify("Выберите папки для подсчёта размера", INFO);
            return;
        }
        self.set_status("Подсчёт размера…");
        self.spawn_ui(
            async move {
                let mut out = vec![];
                let ctrl = JobControl::new();
                for (p, n) in dirs {
                    out.push((n, dir_size(src.as_ref(), &p, &ctrl).await));
                }
                out
            },
            move |app, res| {
                let mut total = 0u64;
                for (n, r) in res {
                    match r {
                        Ok((b, _, _)) => {
                            total += b;
                            app.st.borrow_mut().dir_sizes.insert((tab_id, n), b);
                        }
                        Err(e) => app.notify(&e.msg, ERROR),
                    }
                }
                app.set_status(&format!("Размер: {}", fmt::size(total)));
                if let Some((z, _)) = app.find_tab(tab_id) {
                    app.render_zone(z);
                }
            },
        );
    }


    pub fn op_view(self: &Rc<Self>, zone: usize) {
        let info = {
            let s = self.st.borrow();
            let Some(t) = s.zones[zone].current() else {
                return;
            };
            t.cursor_entry().filter(|e| !e.is_dir()).map(|e| {
                (
                    t.source.clone(),
                    path::join(&t.path, &e.name),
                    e.name.clone(),
                    e.size,
                )
            })
        };
        let Some((src, p, name, size)) = info else {
            self.notify("Выберите файл для просмотра", INFO);
            return;
        };
        self.set_status(&format!("Чтение «{name}»…"));
        let s2 = src.clone();
        let p2 = p.clone();
        self.spawn_ui(
            async move { read_head(s2.as_ref(), &p2, 1024 * 1024).await },
            move |app, r| match r {
                Err(e) => app.notify(&e.msg, ERROR),
                Ok((bytes, truncated)) => {
                    app.ui().set_view_search("".into());
                    app.apply_view_content(&bytes, truncated, size, &name, &p, src);
                    app.ui().set_view_open(true);
                    app.set_status("");
                }
            },
        );
    }

    fn apply_view_content(
        self: &Rc<Self>,
        bytes: &[u8],
        truncated: bool,
        size: u64,
        name: &str,
        p: &str,
        src: Source,
    ) {
        let binary = bytes.iter().take(8192).any(|b| *b == 0);
        let (text, enc_note, enc_idx, crlf) = if binary {
            (
                hex_dump(&bytes[..bytes.len().min(4096)]),
                "двоичный файл — показан hex первых 4 КБ",
                0,
                false,
            )
        } else {
            let idx = detect_encoding(bytes);
            let (t, c) = decode_with_enc(bytes, idx);
            (t, enc_names()[idx], idx, c)
        };
        let notice = format!(
            "{} · {}{}",
            fmt::size(size),
            enc_note,
            if truncated {
                " · показан только первый 1 МБ"
            } else {
                ""
            }
        );
        {
            let mut s = self.st.borrow_mut();
            s.view_target = Some((src, p.to_string(), name.to_string()));
            s.view_full_text = text;
            s.view_size = size;
            s.view_raw_bytes = bytes.to_vec();
            s.view_enc = enc_idx;
            s.view_crlf = crlf;
        }
        let ui = self.ui();
        ui.set_view_title(format!("{name} — {p}").into());
        ui.set_view_notice(notice.into());
        ui.set_view_enc_idx(enc_idx as i32);
        ui.set_view_crlf(crlf);
        self.apply_view_filter("");
        {
            let mut s = self.st.borrow_mut();
            let full = s.view_full_text.clone();
            s.editor.set_text(&full, name);
        }
        let kind = self.st.borrow().editor.font_kind;
        ui.set_view_font_label(kind.label().into());
        let px = self.st.borrow().editor.font_px;
        ui.set_view_editor_font_px(px as i32);
        self.redraw_editor();
    }

    fn apply_view_filter(self: &Rc<Self>, _q: &str) {
        let full = self.st.borrow().view_full_text.clone();
        let ui = self.ui();
        ui.set_view_text(full.clone().into());
        self.view_update_stats(&full);
    }

    pub fn view_search_changed(self: &Rc<Self>, q: &str) {
        self.view_count_matches(q);
        self.redraw_editor();
    }

    pub fn view_update_stats(&self, text: &str) {
        let lines = if text.is_empty() { 0 } else { text.lines().count() };
        let chars = text.chars().count();
        self.ui()
            .set_view_editor_stats(format!("Строк: {lines} · Символов: {chars}").into());
    }

    pub fn view_count_matches(&self, query: &str) {
        let ui = self.ui();
        if query.is_empty() {
            ui.set_view_find_status("".into());
            return;
        }
        let text = ui.get_view_text().to_string();
        let match_case = ui.get_view_match_case();
        let count = if match_case {
            text.matches(query).count()
        } else {
            text.to_lowercase().matches(&query.to_lowercase()).count()
        };
        ui.set_view_find_status(format!("Найдено: {count}").into());
    }

    pub fn redraw_editor(&self) {
        let ui = self.ui();
        let sf = ui.window().scale_factor().max(1.0);
        let w = ((ui.get_view_ed_w().max(100) as f32) * sf).round() as usize;
        let h = ((ui.get_view_ed_h().max(100) as f32) * sf).round() as usize;
        let dark = !ui.global::<crate::Pal>().get_is_light();
        let find_q = ui.get_view_find_text().to_string();
        let match_case = ui.get_view_match_case();
        let show_cursor = ui.get_view_editable();

        let target_px = (ui.get_view_editor_font_px().max(10) as f32) * sf;
        let buf = {
            let mut s = self.st.borrow_mut();
            if (s.editor.font_px - target_px).abs() > 0.2 {
                s.editor.font_px = target_px;
                s.editor.reload_font();
            }
            crate::editor::render_editor(
                &mut s.editor,
                w,
                h,
                dark,
                show_cursor,
                &find_q,
                match_case,
            )
        };
        ui.set_view_editor_screen(slint::Image::from_rgb8(buf));
    }

    fn editor_set_lines(&self, new: &str) {
        let mut s = self.st.borrow_mut();
        s.editor.lines = new.split('\n').map(|x| x.to_string()).collect();
        if s.editor.lines.is_empty() {
            s.editor.lines.push(String::new());
        }
        let ml = s.editor.lines.len().saturating_sub(1);
        s.editor.cursor_line = s.editor.cursor_line.min(ml);
        let ll = s.editor.lines[s.editor.cursor_line].chars().count();
        s.editor.cursor_col = s.editor.cursor_col.min(ll);
        s.editor.scroll_line = s.editor.scroll_line.min(ml);
    }

    pub fn view_cycle_font(&self) {
        let label = {
            let mut s = self.st.borrow_mut();
            s.editor.font_kind = s.editor.font_kind.next();
            s.editor.reload_font();
            s.editor.font_kind.label().to_string()
        };
        self.ui().set_view_font_label(label.into());
        self.redraw_editor();
    }

    pub fn view_open_font_menu(self: &Rc<Self>, x: f32, y: f32) {
        use crate::editor::EditorFontKind;
        let cur = self.st.borrow().editor.font_kind;
        let fonts = [
            EditorFontKind::CourierNew,
            EditorFontKind::Consolas,
            EditorFontKind::Lucida,
        ];
        let entries: Vec<MenuEntry> = fonts
            .iter()
            .map(|f| MenuEntry {
                text: f.label().into(),
                hint: if *f == cur { "●".into() } else { "".into() },
                enabled: true,
                separator: false,
                icon: 0,
            })
            .collect();
        self.show_menu(MenuCtx::EditorFont, entries, x, y);
    }

    pub fn view_editor_key(&self, text: &str, ctrl: bool, shift: bool) -> bool {
        use slint::platform::Key;
        let ui = self.ui();
        let editable = ui.get_view_editable();
        let is_k = |k: Key| text.chars().next() == Some(char::from(k)) && text.chars().count() == 1;

        let mut modified = false;
        let mut handled = true;
        {
            let mut s = self.st.borrow_mut();
            let ed = &mut s.editor;
            if ctrl {
                let low = text.to_lowercase();
                if low == "a" || low == "ф" || text == "\u{0001}" {
                    ed.sel_anchor = Some((0, 0));
                    ed.cursor_line = ed.lines.len().saturating_sub(1);
                    ed.cursor_col = ed.lines[ed.cursor_line].chars().count();
                } else if low == "c" || low == "с" || text == "\u{0003}" {
                    if let Some(sel) = ed.selected_text() {
                        crate::app::set_clipboard(&sel);
                    }
                } else if low == "x" || low == "ч" || text == "\u{0018}" {
                    if let Some(sel) = ed.selected_text() {
                        crate::app::set_clipboard(&sel);
                        if editable {
                            modified = ed.delete_selection();
                        }
                    }
                } else if low == "v" || low == "м" || text == "\u{0016}" {
                    if editable {
                        if let Some(clip) = crate::app::get_clipboard() {
                            ed.delete_selection();
                            ed.insert_str(&clip);
                            modified = true;
                        }
                    }
                } else if low == "z" || low == "я" || text == "\u{001a}" {
                    if editable {
                        modified = ed.undo();
                    }
                } else if low == "y" || low == "н" || text == "\u{0019}" {
                    if editable {
                        modified = ed.redo();
                    }
                } else {
                    handled = false;
                }
            } else if is_k(Key::LeftArrow) || is_k(Key::RightArrow) || is_k(Key::UpArrow) || is_k(Key::DownArrow) || is_k(Key::Home) || is_k(Key::End) {
                if shift && ed.sel_anchor.is_none() {
                    ed.sel_anchor = Some((ed.cursor_line, ed.cursor_col));
                } else if !shift {
                    ed.sel_anchor = None;
                }
                let dl = if is_k(Key::UpArrow) { -1 } else if is_k(Key::DownArrow) { 1 } else { 0 };
                let dc = if is_k(Key::LeftArrow) { -1 } else if is_k(Key::RightArrow) { 1 } else { 0 };
                ed.move_cursor(dl, dc, is_k(Key::Home), is_k(Key::End), 25);
            } else if editable && is_k(Key::Return) {
                ed.delete_selection();
                ed.insert_str("\n");
                modified = true;
            } else if editable && is_k(Key::Tab) {
                ed.delete_selection();
                ed.insert_str("    ");
                modified = true;
            } else if editable && is_k(Key::Backspace) {
                modified = ed.delete_selection() || ed.backspace();
            } else if editable && is_k(Key::Delete) {
                modified = ed.delete_selection() || ed.delete();
            } else if editable {
                let mut chs = text.chars();
                if let (Some(c), None) = (chs.next(), chs.next()) {
                    if !c.is_control() {
                        ed.delete_selection();
                        ed.insert_str(&c.to_string());
                        modified = true;
                    } else {
                        handled = false;
                    }
                } else {
                    handled = false;
                }
            } else {
                handled = false;
            }
        }
        if modified {
            let txt = self.st.borrow().editor.get_text();
            {
                let mut s = self.st.borrow_mut();
                s.view_full_text = txt.clone();
            }
            ui.set_view_text(txt.clone().into());
            ui.set_view_dirty(true);
            self.view_update_stats(&txt);
        }
        if handled {
            self.redraw_editor();
        }
        handled
    }

    pub fn view_font_delta(&self, d: i32) {
        let ui = self.ui();
        ui.set_view_editor_font_px((ui.get_view_editor_font_px() + d).clamp(10, 24));
        self.redraw_editor();
    }

    pub fn view_font_reset(&self) {
        self.ui().set_view_editor_font_px(13);
        self.redraw_editor();
    }

    pub fn view_wheel(&self, d: f32) {
        {
            let mut s = self.st.borrow_mut();
            let ch = s.editor.font.as_ref().map(|f| f.cell_h).unwrap_or(17) as f32;
            let lines = (d / ch).trunc() as i64;
            if lines != 0 {
                let max = s.editor.lines.len().saturating_sub(1) as i64;
                let nl = s.editor.scroll_line as i64 - lines;
                s.editor.scroll_line = nl.clamp(0, max) as usize;
            }
        }
        self.redraw_editor();
    }

    pub fn view_click(&self, x: f32, y: f32) {
        {
            let mut s = self.st.borrow_mut();
            let Some(f) = s.editor.font.as_ref() else {
                return;
            };
            let cw = f.cell_w as f32;
            let ch = f.cell_h as f32;
            let digits = s.editor.lines.len().max(1).to_string().len().max(3);
            let gutter = ((digits + 2) * f.cell_w) as f32;
            let max_line = s.editor.lines.len().saturating_sub(1) as isize;
            let li = s.editor.scroll_line as isize + (y / ch) as isize;
            let col = s.editor.scroll_col as isize + ((x - gutter - cw) / cw).floor() as isize;
            let cur_line = li.clamp(0, max_line) as usize;
            let line_len = s.editor.lines[cur_line].chars().count() as isize;
            let e = &mut s.editor;
            e.cursor_line = cur_line;
            e.cursor_col = col.clamp(0, line_len) as usize;
        }
        self.redraw_editor();
    }

    pub fn view_replace(&self, all: bool) {
        let ui = self.ui();
        let find = ui.get_view_find_text().to_string();
        let repl = ui.get_view_replace_text().to_string();
        if find.is_empty() {
            return;
        }
        let text = ui.get_view_text().to_string();
        let match_case = ui.get_view_match_case();

        let (new_text, replaced) = if match_case {
            if all {
                let cnt = text.matches(&find).count();
                (text.replace(&find, &repl), cnt)
            } else if let Some(pos) = text.find(&find) {
                let mut out = String::with_capacity(text.len());
                out.push_str(&text[..pos]);
                out.push_str(&repl);
                out.push_str(&text[pos + find.len()..]);
                (out, 1)
            } else {
                (text, 0)
            }
        } else {
            let low_text = text.to_lowercase();
            let low_find = find.to_lowercase();
            if low_find.is_empty() {
                (text, 0)
            } else {
                let mut out = String::with_capacity(text.len());
                let mut idx = 0;
                let mut cnt = 0;
                while let Some(rel) = low_text[idx..].find(&low_find) {
                    let abs = idx + rel;
                    out.push_str(&text[idx..abs]);
                    out.push_str(&repl);
                    idx = abs + low_find.len();
                    cnt += 1;
                    if !all {
                        break;
                    }
                }
                out.push_str(&text[idx..]);
                (out, cnt)
            }
        };

        if replaced > 0 {
            ui.set_view_text(new_text.clone().into());
            ui.set_view_dirty(true);
            self.editor_set_lines(&new_text);
            self.view_update_stats(&new_text);
            self.view_count_matches(&find);
            self.redraw_editor();
            self.notify(&format!("Заменено: {replaced}"), INFO);
        } else {
            self.notify("Совпадений не найдено", INFO);
        }
    }

    pub fn view_format_json(&self) {
        let ui = self.ui();
        let raw = ui.get_view_text().to_string();
        match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(v) => {
                if let Ok(pretty) = serde_json::to_string_pretty(&v) {
                    ui.set_view_text(pretty.clone().into());
                    ui.set_view_dirty(true);
                    self.editor_set_lines(&pretty);
                    self.view_update_stats(&pretty);
                    self.redraw_editor();
                }
            }
            Err(e) => self.notify(&format!("Невалидный JSON: {e}"), ERROR),
        }
    }

    pub fn view_trim_trailing(&self) {
        let ui = self.ui();
        let raw = ui.get_view_text().to_string();
        let cleaned: Vec<&str> = raw.lines().map(|l| l.trim_end()).collect();
        let mut out = cleaned.join("\n");
        if raw.ends_with('\n') {
            out.push('\n');
        }
        if out != raw {
            ui.set_view_text(out.clone().into());
            ui.set_view_dirty(true);
            self.editor_set_lines(&out);
            self.view_update_stats(&out);
            self.redraw_editor();
            self.notify("Хвостовые пробелы удалены", INFO);
        }
    }

    pub fn view_refresh(self: &Rc<Self>) {
        let Some((src, p, name)) = self.st.borrow().view_target.clone() else {
            return;
        };
        self.set_status(&format!("Обновление «{name}»…"));
        let s2 = src.clone();
        let p2 = p.clone();
        self.spawn_ui(
            async move { read_head(s2.as_ref(), &p2, 1024 * 1024).await },
            move |app, r| match r {
                Err(e) => {
                    app.notify(&e.msg, ERROR);
                    app.set_status("");
                }
                Ok((bytes, truncated)) => {
                    let size = app.st.borrow().view_size;
                    app.apply_view_content(&bytes, truncated, size, &name, &p, src);
                    app.set_status("");
                }
            },
        );
    }

    pub fn view_copy(&self) {
        let t = self.ui().get_view_text().to_string();
        match arboard::Clipboard::new().and_then(|mut c| c.set_text(t)) {
            Ok(()) => self.notify("Текст скопирован", SUCCESS),
            Err(e) => self.notify(&format!("Буфер обмена недоступен: {e}"), WARNING),
        }
    }

    pub fn view_edit(self: &Rc<Self>) {
        let ui = self.ui();
        ui.set_view_editable(true);
        ui.set_view_dirty(false);
        self.redraw_editor();
    }

    pub fn view_text_edited(self: &Rc<Self>, t: &str) {
        self.st.borrow_mut().view_full_text = t.to_string();
    }

    pub fn view_cycle_encoding(self: &Rc<Self>) {
        let (enc, raw) = {
            let mut s = self.st.borrow_mut();
            s.view_enc = (s.view_enc + 1) % 5;
            (s.view_enc, s.view_raw_bytes.clone())
        };
        let dirty = self.ui().get_view_dirty();
        if !dirty {
            let (text, crlf2) = decode_with_enc(&raw, enc);
            {
                let mut s = self.st.borrow_mut();
                s.view_full_text = text;
                s.view_crlf = crlf2;
            }
            let ui = self.ui();
            ui.set_view_enc_idx(enc as i32);
            ui.set_view_crlf(crlf2);
            self.apply_view_filter("");
            self.editor_set_lines(&self.st.borrow().view_full_text.clone());
            let find = ui.get_view_find_text().to_string();
            self.view_count_matches(&find);
            self.redraw_editor();
        } else {
            self.ui().set_view_enc_idx(enc as i32);
        }
    }

    pub fn view_toggle_eol(self: &Rc<Self>) {
        let crlf = {
            let mut s = self.st.borrow_mut();
            s.view_crlf = !s.view_crlf;
            s.view_crlf
        };
        self.ui().set_view_crlf(crlf);
    }

    pub fn view_save(self: &Rc<Self>) {
        let Some((src, p, name)) = self.st.borrow().view_target.clone() else {
            return;
        };
        let text = self.st.borrow().editor.get_text();
        let (enc, crlf) = {
            let s = self.st.borrow();
            (s.view_enc, s.view_crlf)
        };
        let bytes = encode_with_enc(&text, enc, crlf);
        let (s2, p2, b2) = (src.clone(), p.clone(), bytes.clone());
        self.set_status(&format!("Сохранение «{name}»…"));
        self.spawn_ui(
            async move { write_all_bytes(s2.as_ref(), &p2, &b2).await },
            move |app, r| match r {
                Err(e) => {
                    app.notify(&e.msg, ERROR);
                    app.set_status("");
                }
                Ok(()) => {
                    {
                        let mut s = app.st.borrow_mut();
                        s.view_raw_bytes = bytes.clone();
                    }
                    app.ui().set_view_dirty(false);
                    app.notify(&format!("Сохранено: {name}"), SUCCESS);
                    app.view_refresh();
                }
            },
        );
    }

    pub fn view_open_external(self: &Rc<Self>) {
        let ctx = self.st.borrow().view_target.clone();
        self.ui().set_view_open(false);
        if let Some((src, p, name)) = ctx {
            self.edit_file(src, p, name);
        }
    }

    pub fn view_close(&self) {
        self.ui().set_view_open(false);
        self.ui().invoke_focus_main();
    }


    pub fn op_edit(self: &Rc<Self>, zone: usize) {
        let info = {
            let s = self.st.borrow();
            let Some(t) = s.zones[zone].current() else {
                return;
            };
            t.cursor_entry().filter(|e| !e.is_dir()).map(|e| {
                (
                    t.source.clone(),
                    path::join(&t.path, &e.name),
                    e.name.clone(),
                    e.size,
                )
            })
        };
        let Some((src, p, name, size)) = info else {
            self.notify("Выберите файл для правки", INFO);
            return;
        };
        if size > 4 * 1024 * 1024 {
            self.notify("Файл больше 4 МБ — открыт внешний редактор", WARNING);
            self.edit_file(src, p, name);
            return;
        }
        self.set_status(&format!("Чтение «{name}» для правки…"));
        let s2 = src.clone();
        let p2 = p.clone();
        self.spawn_ui(
            async move { read_head(s2.as_ref(), &p2, 4 * 1024 * 1024).await },
            move |app, r| match r {
                Err(e) => {
                    app.notify(&e.msg, ERROR);
                    app.set_status("");
                }
                Ok((bytes, truncated)) => {
                    if truncated || bytes.iter().take(8192).any(|b| *b == 0) {
                        app.notify("Файл бинарный или больше 4 МБ — открыт внешний редактор", WARNING);
                        app.set_status("");
                        app.edit_file(src, p, name);
                        return;
                    }
                    // CodeMirror-редактор CashControl, если он рядом: полный
                    // редактор вместо встроенного ViewerDialog; watcher
                    // подхватит каждое Ctrl+S. Фолбэк — прежний ViewerDialog.
                    if app.cashcontrol_editor_available() {
                        app.set_status("");
                        app.edit_file(src, p, name);
                        return;
                    }
                    let ui = app.ui();
                    ui.set_view_search("".into());
                    ui.set_view_editable(true);
                    ui.set_view_dirty(false);
                    app.apply_view_content(&bytes, truncated, size, &name, &p, src);
                    ui.set_view_open(true);
                    app.set_status("");
                }
            },
        );
    }

    pub fn edit_file(self: &Rc<Self>, src: Source, remote: String, name: String) {
        if src.kind() == SourceKind::Local {
            let o = self.opener.clone();
            let local = PathBuf::from(if cfg!(windows) {
                remote.replace('/', "\\")
            } else {
                remote.clone()
            });
            self.rt.spawn_blocking(move || o(&local));
            return;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir()
            .join("ccfiles-edit")
            .join(format!("{}-{nanos}", std::process::id()));
        let local = dir.join(&name);
        self.set_status(&format!("Загрузка «{name}» для правки…"));
        let (s2, r2, l2, d2) = (src.clone(), remote.clone(), local.clone(), dir.clone());
        self.spawn_ui(
            async move {
                tokio::fs::create_dir_all(&d2)
                    .await
                    .map_err(|e| FsError::other(e.to_string()))?;
                let mut r = s2.open_read(&r2, 0).await?;
                let mut f = tokio::fs::File::create(&l2)
                    .await
                    .map_err(|e| FsError::other(e.to_string()))?;
                tokio::io::copy(&mut r, &mut f)
                    .await
                    .map_err(|e| FsError::other(format!("Ошибка чтения: {e}")))?;
                use tokio::io::AsyncWriteExt;
                f.flush().await.map_err(|e| FsError::other(e.to_string()))?;
                Ok::<(), FsError>(())
            },
            move |app, r| match r {
                Err(e) => app.notify(&e.msg, ERROR),
                Ok(()) => {
                    app.set_status("");
                    let theme = app.ui().global::<crate::Pal>().get_theme_name().to_string();
                    if !app.launch_cashcontrol_editor(&local, &remote, &theme) {
                        let o = app.opener.clone();
                        let lp = local.clone();
                        app.rt.spawn_blocking(move || o(&lp));
                    }
                    app.watch_edit(src, remote, name, local);
                }
            },
        );
    }

    /// CashControl.exe с GUI-редактором доступен? (рядом с cc-files.exe
    /// или на уровень выше — layout dist\CashControl{,bin}).
    fn cashcontrol_editor_available(self: &Rc<Self>) -> bool {
        find_cashcontrol_exe().is_some() && webview2_present()
    }

    /// Запуск CashControl.exe --editor <локальный темп> --title <путь на
    /// кассе>. Возвращает false, если редактор недоступен (фолбэк).
    fn launch_cashcontrol_editor(
        self: &Rc<Self>,
        local: &PathBuf,
        remote: &str,
        theme: &str,
    ) -> bool {
        if !self.cashcontrol_editor_available() {
            return false;
        }
        let Some(exe) = find_cashcontrol_exe() else {
            return false;
        };
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--editor").arg(local);
        cmd.arg("--title").arg(remote);
        cmd.arg("--theme").arg(theme);
        self.rt.spawn_blocking(move || {
            let _ = cmd.spawn();
        });
        self.notify("Открыт редактор CashControl (Ctrl+S — сохранить на кассу)", SUCCESS);
        true
    }

    fn watch_edit(self: &Rc<Self>, src: Source, remote: String, name: String, local: PathBuf) {
        let app_id = self.id;
        let l2 = local.clone();
        let task = self.rt.spawn(async move {
            let stamp = |p: &PathBuf| {
                std::fs::metadata(p)
                    .ok()
                    .map(|m| (m.len(), m.modified().ok()))
            };
            let mut last = stamp(&l2);
            let mut pending: Option<(u64, Option<std::time::SystemTime>)> = None;
            for _ in 0..(4 * 3600) {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let cur = stamp(&l2);
                if cur != last {
                                        if pending == cur {
                        last = cur;
                        pending = None;
                        let parent = path::parent(&remote).unwrap_or_else(|| "/".into());
                        let lfs: Source = Arc::new(crate::local::LocalFs);
                        let entry = match lfs.stat(&path::normalize(&l2.to_string_lossy())).await {
                            Ok(e) => e,
                            Err(_) => continue,
                        };
                        let out = run_copy(
                            lfs,
                            vec![(
                                path::normalize(&l2.to_string_lossy()),
                                Entry {
                                    name: path::file_name(&remote).unwrap_or_default(),
                                    ..entry
                                },
                            )],
                            src.clone(),
                            parent,
                            CopyOptions {
                                policy: ConflictPolicy::Overwrite,
                                ..Default::default()
                            },
                            Arc::new(FixedResolver(Decision::Overwrite)),
                            JobControl::new(),
                            Arc::new(|_| {}),
                        )
                        .await;
                        let (n, ok) = (name.clone(), out.errors.is_empty());
                        let msg = if ok {
                            format!("«{n}» сохранён на сервере")
                        } else {
                            format!(
                                "Не удалось сохранить «{n}»: {}",
                                out.errors.first().cloned().unwrap_or_default()
                            )
                        };
                        let sid = src.id();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(a) = app_by_id(app_id) {
                                a.notify(&msg, if ok { SUCCESS } else { ERROR });
                                if ok {
                                    a.refresh_sources(&[sid]);
                                }
                            }
                        });
                    } else {
                        pending = cur;
                    }
                }
            }
        });
        self.st.borrow_mut().edits.push(EditSession {
            local,
            abort: task.abort_handle(),
        });
    }


    pub fn op_props(self: &Rc<Self>, zone: usize) {
        let info = {
            let s = self.st.borrow();
            let Some(t) = s.zones[zone].current() else {
                return;
            };
            t.cursor_entry()
                .cloned()
                .map(|e| (t.id, t.source.clone(), path::join(&t.path, &e.name), e))
        };
        let Some((tab_id, src, p, e)) = info else {
            return;
        };
        let ui = self.ui();
        ui.set_props_name(e.name.clone().into());
        ui.set_props_path(p.clone().into());
        ui.set_props_kind(
            match e.kind {
                EntryKind::Dir => "Папка",
                EntryKind::File => "Файл",
                EntryKind::Symlink => {
                    if e.link_to_dir {
                        "Ссылка на папку"
                    } else {
                        "Ссылка"
                    }
                }
            }
            .into(),
        );
        ui.set_props_size(
            if e.is_dir() {
                "считаю…".to_string()
            } else {
                format!("{} ({} байт)", fmt::size(e.size), e.size)
            }
            .into(),
        );
        ui.set_props_modified(fmt::datetime(e.modified).into());
        ui.set_props_owner(e.owner.clone().unwrap_or_else(|| "—".into()).into());
        ui.set_props_can_chmod(e.mode.is_some());
        ui.set_props_mode(
            e.mode
                .map(|m| format!("{:03o}", m & 0o7777))
                .unwrap_or_default()
                .into(),
        );
        ui.set_props_rwx(e.mode.map(fmt::rwx).unwrap_or_default().into());
        ui.set_props_error("".into());
        ui.set_props_open(true);
        self.st.borrow_mut().props_ctx = Some((tab_id, p.clone(), e.clone()));
        if e.is_dir() {
            let s2 = src.clone();
            self.spawn_ui(
                async move { dir_size(s2.as_ref(), &p, &JobControl::new()).await },
                move |app, r| {
                    if app.st.borrow().props_ctx.is_none() {
                        return;
                    }
                    let ui = app.ui();
                    match r {
                        Ok((b, f, d)) => ui.set_props_size(
                            format!(
                                "{} · {}, {}",
                                fmt::size(b),
                                fmt::plural(f, "файл", "файла", "файлов"),
                                fmt::plural(d, "папка", "папки", "папок")
                            )
                            .into(),
                        ),
                        Err(e) => ui.set_props_size(format!("не удалось: {}", e.msg).into()),
                    }
                },
            );
        }
    }

    pub fn props_mode_edited(&self, text: String) {
        let ui = self.ui();
        match fmt::parse_octal(&text) {
            Some(m) => {
                ui.set_props_rwx(fmt::rwx(m).into());
                ui.set_props_error("".into());
            }
            None => ui.set_props_rwx("?????????".into()),
        }
    }

    pub fn props_apply(self: &Rc<Self>) {
        let ui = self.ui();
        let Some(mode) = fmt::parse_octal(&ui.get_props_mode()) else {
            ui.set_props_error("Права — восьмеричное число, например 644 или 755".into());
            return;
        };
        let ctx = self.st.borrow().props_ctx.clone();
        let Some((tab_id, p, _)) = ctx else { return };
        let Some(src) = self.with_tab(tab_id, |t| t.source.clone()) else {
            return;
        };
        self.spawn_ui(
            async move { src.chmod(&p, mode).await },
            move |app, r| match r {
                Ok(()) => {
                    app.notify("Права изменены", SUCCESS);
                    app.ui().set_props_open(false);
                    app.st.borrow_mut().props_ctx = None;
                    app.refresh_after_change(tab_id, None);
                }
                Err(e) => app.ui().set_props_error(e.msg.into()),
            },
        );
    }

    pub fn props_close(&self) {
        self.ui().set_props_open(false);
        self.st.borrow_mut().props_ctx = None;
        self.ui().invoke_focus_main();
    }


    pub fn op_select_mask(self: &Rc<Self>, zone: usize, select: bool) {
        self.ask_input(
            if select {
                "Выделить по маске"
            } else {
                "Снять выделение по маске"
            },
            "Маска (например *.log;*.txt, исключения после |):",
            "*.*",
            if select {
                "Выделить"
            } else {
                "Снять"
            },
            None,
            move |app, mask| {
                let n = app
                    .with_cur(zone, |t| t.select_mask(&mask, select))
                    .unwrap_or(0);
                app.render_flags(zone);
                app.set_status(&format!(
                    "{}: {}",
                    if select {
                        "Выделено"
                    } else {
                        "Снято"
                    },
                    fmt::plural(n, "файл", "файла", "файлов")
                ));
            },
        );
    }

    pub fn compare_panes(self: &Rc<Self>) {
        let (a, b) = {
            let s = self.st.borrow();
            match (s.zones[0].current(), s.zones[1].current()) {
                (Some(a), Some(b)) => {
                    let (sa, sb) = compare_select(a, b);
                    (sa, sb)
                }
                _ => return,
            }
        };
        let (na, nb) = (a.len(), b.len());
        self.with_cur(0, |t| t.selected = a);
        self.with_cur(1, |t| t.selected = b);
        self.render_flags(0);
        self.render_flags(1);
        self.set_status(&format!(
            "Сравнение: слева {}, справа {} (нет напротив или отличаются)",
            fmt::plural(na, "файл", "файла", "файлов"),
            fmt::plural(nb, "файл", "файла", "файлов")
        ));
    }

    pub fn mirror_path(self: &Rc<Self>) {
        let zone = self.active_zone();
        let info = self.st.borrow().zones[zone]
            .current()
            .map(|t| (t.source.clone(), t.profile.clone(), t.path.clone()));
        if let Some((src, prof, p)) = info {
            self.open_tab(1 - zone, src, prof, &p);
            self.st.borrow_mut().active = zone;
            self.render_all();
        }
    }

    pub fn swap_panes(self: &Rc<Self>) {
        {
            let mut s = self.st.borrow_mut();
            let (l, r) = s.zones.split_at_mut(1);
            std::mem::swap(&mut l[0], &mut r[0]);
            s.active = 1 - s.active;
        }
        self.render_all();
        self.schedule_save();
    }

        pub fn shutdown(self: &Rc<Self>) {
        self.save_session_now();
        let mut s = self.st.borrow_mut();
        s.closing = true;
        for e in s.edits.drain(..) {
            e.abort.abort();
            if let Some(d) = e.local.parent() {
                let _ = std::fs::remove_dir_all(d);
            }
        }
        drop(s);
        self.queue.cancel_all();
        let srcs: Vec<Source> = self.st.borrow().sources.values().cloned().collect();
        for src in srcs {
            self.rt.spawn(async move { src.close().await });
        }
    }

        pub fn request_close(self: &Rc<Self>) -> slint::CloseRequestResponse {
        let active = self
            .st
            .borrow()
            .jobs
            .iter()
            .filter(|j| !j.state.is_finished())
            .count();
        if active == 0 {
            self.shutdown();
            return slint::CloseRequestResponse::HideWindow;
        }
        self.ask_confirm(
            "Есть незавершённые задания",
            &format!(
                "В очереди {} ещё выполняется. Закрыть окно и отменить их?",
                fmt::plural(active, "задание", "задания", "заданий")
            ),
            "Закрыть и отменить",
            true,
            |app| {
                app.shutdown();
                let _ = app.ui().hide();
            },
        );
        slint::CloseRequestResponse::KeepWindowShown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoding() {
        assert_eq!(decode_text("привет".as_bytes()).1, "UTF-8");
        let (cp, _, _) = encoding_rs::WINDOWS_1251.encode("Касса №1");
        let (t, e) = decode_text(&cp);
        assert_eq!((t.as_str(), e), ("Касса №1", "Windows-1251"));
                let full = "ааааа".as_bytes();
        let cut = &full[..full.len() - 1];
        assert_eq!(decode_text(cut).1, "UTF-8");
        let h = hex_dump(b"AB\x00\xffxyz0123456789abcdef");
        assert!(h.starts_with("00000000  41 42 00 ff"));
        assert!(h.lines().count() == 2);
    }

    #[test]
    fn row_menu_shapes() {
        assert_eq!(row_actions(false, true).len(), 1);
        assert!(row_actions(true, false)
            .iter()
            .any(|a| matches!(a, Some((RowAct::OpenNewTab, _, _)))));
        assert!(row_actions(false, false)
            .iter()
            .any(|a| matches!(a, Some((RowAct::Edit, _, _)))));
        assert!(row_actions(false, false)
            .iter()
            .all(|a| !matches!(a, Some((RowAct::Open, _, _)))));
    }
}
