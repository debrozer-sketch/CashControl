//! Подключение callback-ов Slint к контроллеру.

use std::rc::Rc;

use slint::{ComponentHandle, SharedString};

use crate::app::App;
use crate::MainWindow;

pub fn bind(app: &Rc<App>) {
    let ui: MainWindow = app.ui();
    macro_rules! on {
        ($setter:ident, |$a:ident $(, $p:ident)*| $body:expr) => {{
            let $a = app.clone();
            ui.$setter(move |$($p),*| $body);
        }};
    }
    let z = |i: i32| i.clamp(0, 1) as usize;
    on!(on_zone_activated, |a, i| a
        .set_active_zone(i.clamp(0, 1) as usize));
    on!(on_tab_activate, |a, zn, t| a
        .tab_activate(zn.clamp(0, 1) as usize, t.max(0) as usize));
    on!(on_tab_close, |a, zn, t| a
        .tab_close(zn.clamp(0, 1) as usize, t.max(0) as usize));
    on!(on_tab_new, |a, zn| {
        let zn = zn.clamp(0, 1) as usize;
        let idx = a.st.borrow().zones[zn].active;
        if a.st.borrow().zones[zn].tabs.is_empty() {
            a.open_local(zn)
        } else {
            a.tab_duplicate(zn, idx)
        }
    });
    on!(on_tab_menu, |a, zn, t, x, y| a.tab_menu(
        zn.clamp(0, 1) as usize,
        t.max(0) as usize,
        x,
        y
    ));
    on!(on_row_clicked, |a, zn, r, c, s| a.row_clicked(
        zn.clamp(0, 1) as usize,
        r.max(0) as usize,
        c,
        s
    ));
    on!(on_row_context, |a, zn, r, x, y| a.row_context(
        zn.clamp(0, 1) as usize,
        r.max(0) as usize,
        x,
        y
    ));
    on!(on_header_clicked, |a, zn, c| a
        .header_clicked(zn.clamp(0, 1) as usize, c));
    on!(on_go_back, |a, zn| a.go_back(zn.clamp(0, 1) as usize));
    on!(on_go_forward, |a, zn| a.go_forward(zn.clamp(0, 1) as usize));
    on!(on_go_up, |a, zn| a.go_up(zn.clamp(0, 1) as usize));
    on!(on_go_home, |a, zn| a.go_home(zn.clamp(0, 1) as usize));
    on!(on_refresh, |a, zn| a.refresh(zn.clamp(0, 1) as usize));
    on!(on_path_submitted, |a, zn, p| a
        .path_submitted(zn.clamp(0, 1) as usize, p.to_string()));
    on!(on_connection_menu, |a, zn, x, y| a.connection_menu(
        zn.clamp(0, 1) as usize,
        x,
        y
    ));
    on!(on_favorites_menu, |a, zn, x, y| a.favorites_menu(
        zn.clamp(0, 1) as usize,
        x,
        y
    ));
    on!(on_toggle_hidden, |a, zn| a
        .toggle_hidden(zn.clamp(0, 1) as usize));
    on!(on_filter_edited, |a, zn, t| a
        .filter_edited(zn.clamp(0, 1) as usize, t.to_string()));
    on!(on_retry, |a, zn| {
        let zn = zn.clamp(0, 1) as usize;
        a.refresh(zn)
    });
    {
        let a = app.clone();
        ui.on_key(move |t, c, s, al, p| a.on_key(&t, c, s, al, p));
    }
    on!(on_fkey, |a, n| a.fkey(n));
    on!(on_toggle_queue, |a| {
        let ui = a.ui();
        ui.set_queue_open(!ui.get_queue_open());
    });
    on!(on_open_connections, |a| {
        let zn = a.active_zone();
        a.show_connections(zn)
    });
    on!(on_compare_panes, |a| a.compare_panes());
    on!(on_mirror_path, |a| a.mirror_path());
    on!(on_swap_panes, |a| a.swap_panes());
    on!(on_job_pause, |a, i| a.job_pause(i));
    on!(on_job_resume, |a, i| a.job_resume(i));
    on!(on_job_cancel, |a, i| a.job_cancel(i));
    on!(on_queue_clear, |a| a.queue_clear());
    on!(on_queue_cancel_all, |a| a.queue_cancel_all());
    {
        let a = app.clone();
        ui.on_drag_label_request(move |zn| {
            SharedString::from(a.drag_label(zn.clamp(0, 1) as usize))
        });
    }
    on!(on_dropped_on_zone, |a, s, d| a.drag_drop(
        s.clamp(0, 1) as usize,
        d.clamp(0, 1) as usize
    ));
    // диалоги
    on!(on_confirm_result, |a, ok| a.confirm_result(ok));
    on!(on_input_result, |a, ok, t| a
        .input_result(ok, t.to_string()));
    on!(on_copy_result, |a, ok| a.copy_result(ok));
    on!(on_conflict_decided, |a, d, all| a.conflict_decided(d, all));
    on!(on_pw_result, |a, ok, t| a.pw_result(ok, t.to_string()));
    on!(on_hk_decided, |a, d| a.hk_decided(d));
    on!(on_view_copy, |a| a.view_copy());
    on!(on_view_edit, |a| a.view_edit());
    on!(on_view_close, |a| a.view_close());
    on!(on_view_search_changed, |a, q| a
        .view_search_changed(&q.to_string()));
    on!(on_view_refresh, |a| a.view_refresh());
    on!(on_view_text_edited, |a, t| a
        .view_text_edited(&t.to_string()));
    on!(on_view_cycle_encoding, |a| a.view_cycle_encoding());
    on!(on_view_toggle_eol, |a| a.view_toggle_eol());
    on!(on_view_save, |a| a.view_save());
    on!(on_view_open_external, |a| a.view_open_external());
    on!(on_view_replace_one, |a| a.view_replace(false));
    on!(on_view_replace_all, |a| a.view_replace(true));
    on!(on_view_format_json, |a| a.view_format_json());
    on!(on_view_trim_trailing, |a| a.view_trim_trailing());
    on!(on_view_cycle_font, |a| a.view_cycle_font());
    on!(on_view_font_minus, |a| a.view_font_delta(-1));
    on!(on_view_font_plus, |a| a.view_font_delta(1));
    on!(on_view_font_reset, |a| a.view_font_reset());
    on!(on_view_editor_wheel, |a, d| a.view_wheel(d));
    on!(on_view_editor_click, |a, x, y| a.view_click(x, y));
    on!(on_view_editor_resized, |a, _w, _h| a.redraw_editor());
    on!(on_view_open_font_menu, |a, x, y| a.view_open_font_menu(x, y));
    {
        let a = app.clone();
        ui.on_view_editor_key(move |t: SharedString, ctrl: bool, shift: bool| a
            .view_editor_key(t.as_str(), ctrl, shift));
    }
    on!(on_view_editor_mouse_down, |a, x, y, sh| {
        let sf = a.ui().window().scale_factor().max(1.0);
        {
            let mut s = a.st.borrow_mut();
            let (l, c) = s.editor.px_to_cell(x, y, sf);
            if !sh {
                s.editor.sel_anchor = Some((l, c));
            }
            s.editor.cursor_line = l;
            s.editor.cursor_col = c;
        }
        a.redraw_editor();
    });
    on!(on_view_editor_mouse_drag, |a, x, y| {
        let sf = a.ui().window().scale_factor().max(1.0);
        {
            let mut s = a.st.borrow_mut();
            let (l, c) = s.editor.px_to_cell(x, y, sf);
            s.editor.cursor_line = l;
            s.editor.cursor_col = c;
        }
        a.redraw_editor();
    });
    on!(on_props_mode_edited, |a, t| a
        .props_mode_edited(t.to_string()));
    on!(on_props_apply, |a| a.props_apply());
    on!(on_props_close, |a| a.props_close());
    on!(on_conn_pick, |a, i| a.conn_pick(i));
    on!(on_conn_new, |a| a.conn_new());
    on!(on_conn_remove, |a| a.conn_remove());
    on!(on_conn_save, |a| {
        a.conn_save();
    });
    on!(on_conn_connect, |a| a.conn_connect());
    on!(on_conn_browse_key, |a| a.conn_browse_key());
    on!(on_conn_close, |a| {
        a.ui().set_conn_open(false);
        a.ui().invoke_focus_main();
    });
    on!(on_menu_picked, |a, i| a.menu_picked(i.max(0) as usize));
    on!(on_menu_dismissed, |a| a.menu_dismissed());
    {
        let a = app.clone();
        ui.window().on_close_requested(move || a.request_close());
    }
    let _ = z;
}
