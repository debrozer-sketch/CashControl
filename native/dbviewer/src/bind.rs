//! Подключение callback-ов Slint к контроллеру.

use slint::ComponentHandle;
use std::rc::Rc;

use crate::app::{App, MenuCtx};
use crate::ViewerWindow;

pub fn bind(app: &Rc<App>) {
    let ui: ViewerWindow = app.ui();
    macro_rules! on {
        ($setter:ident, |$a:ident $(, $p:ident)*| $body:expr) => {{
            let $a = app.clone();
            ui.$setter(move |$($p),*| $body);
        }};
    }
    // шапка / вкладки
    on!(on_refresh_clicked, |a| a.refresh_clicked());
    on!(on_toggle_console, |a| a.toggle_console());
    on!(on_tab_activate, |a, i| a.activate_tab(i.max(0) as usize));
    on!(on_tab_close, |a, i| a.close_tab(i.max(0) as usize));
    // левая панель
    on!(on_db_selected, |a, v| a.db_selected(v.to_string()));
    on!(on_tables_search_edited, |a, _t| a.apply_tables_search());
    on!(on_table_clicked, |a, i| a.table_clicked(i));
    on!(on_table_activated, |a, i| a.table_activated(i));
    on!(on_table_context, |a, i, x, y| a.table_context(i, x, y));
    // панель данных
    on!(on_filter_edited, |a, t| a.filter_edited(t.to_string()));
    on!(on_apply_filter, |a| a.apply_filter());
    on!(on_reset_filter, |a| a.reset_filter());
    on!(on_import_csv, |a| a.import_csv());
    on!(on_export_csv, |a| a.export("csv"));
    on!(on_export_json, |a| a.export("json"));
    on!(on_delete_rows, |a| a.delete_selected());
    on!(on_cancel_edits, |a| a.cancel_edits());
    on!(on_save_edits, |a| a.save_edits());
    on!(on_search_edited, |a, t| a.search_edited(t.to_string()));
    on!(on_search_accepted, |a| a.search_accepted());
    on!(on_search_col_selected, |a, i| a.search_col_selected(i));
    on!(on_reset_search, |a| a.reset_search());
    on!(on_quick_toggled, |a, b| a.quick_toggled(b));
    on!(on_prev_page, |a| a.go_page(-1));
    on!(on_next_page, |a| a.go_page(1));
    on!(on_size_selected, |a, i| a.size_selected(i));
    on!(on_reload, |a| if let Some(id) = a.active_id() {
        a.reload(id)
    });
    on!(on_header_clicked, |a, c| a.header_clicked(c));
    on!(on_col_resized, |a, c, w| {
        if let Some(id) = a.active_id() {
            let g = a.with_tab(id, |t| t.grid.clone());
            if let Some(g) = g {
                g.set_col_width(c.max(0) as usize, w);
                a.ui().set_total_w(g.total_width());
            }
        }
    });
    on!(on_cell_pressed, |a, r, c, ctrl, shift| a
        .cell_pressed(false, r, c, ctrl, shift));
    on!(on_cell_dragged, |a, r, c| a.cell_dragged(false, r, c));
    {
        let a = app.clone();
        ui.on_cell_double(move |r, c| a.cell_double(false, r, c));
    }
    {
        let a = app.clone();
        ui.on_edit_text_for(move |r, c| a.edit_text_for(false, r, c).into());
    }
    on!(on_cell_commit, |a, r, c, t| a.cell_commit(
        r,
        c,
        t.to_string()
    ));
    on!(on_grid_context, |a, r, c, x, y| a
        .grid_context(false, r, c, x, y));
    on!(on_key_delete, |a| a.delete_selected());
    on!(on_key_nav, |a, d| a.key_nav(d));
    on!(on_grid_viewport, |a, w| a.grid_viewport(w));
    // консоль
    on!(on_run, |a| a.execute(None));
    on!(on_cancel_run, |a| a.cancel_run());
    on!(on_history_menu, |a, x, y| a.history_menu(x, y));
    on!(on_bookmark_menu, |a, x, y| a.bookmark_menu(x, y));
    on!(on_res_export_csv, |a| a.res_export("csv"));
    on!(on_res_export_json, |a| a.res_export("json"));
    on!(on_copy_result, |a| a.copy_result());
    on!(on_clear_editor, |a| a.clear_editor());
    on!(on_confirm_toggled, |a, b| a.confirm_toggled(b));
    on!(on_editor_edited, |a| a.editor_edited());
    {
        let a = app.clone();
        ui.on_editor_key(move |k| a.editor_key(k));
    }
    on!(on_comp_picked, |a, i| a.apply_completion(i.max(0) as usize));
    on!(on_res_cell_pressed, |a, r, c, ctrl, shift| a
        .cell_pressed(true, r, c, ctrl, shift));
    on!(on_res_cell_dragged, |a, r, c| a.cell_dragged(true, r, c));
    {
        let a = app.clone();
        ui.on_res_cell_double(move |r, c| a.cell_double(true, r, c));
    }
    {
        let a = app.clone();
        ui.on_res_edit_text_for(move |r, c| a.edit_text_for(true, r, c).into());
    }
    on!(on_res_context, |a, r, c, x, y| a
        .grid_context(true, r, c, x, y));
    on!(on_res_viewport, |a, w| a.res_viewport(w));
    // оверлеи
    on!(on_confirm_result, |a, ok| a.confirm_result(ok));
    on!(on_cell_copy, |a| a.cell_copy());
    on!(on_cell_close, |a| a.ui().set_cell_open(false));
    on!(on_edit_apply, |a, t| a.edit_dialog_apply(t.to_string()));
    on!(on_edit_close, |a| a.ui().set_edit_open(false));
    on!(on_input_result, |a, ok, t| a
        .input_result(ok, t.to_string()));
    on!(on_bm_delete, |a, i| a.bm_delete(i));
    on!(on_bm_close, |a| a.ui().set_bm_open(false));
    on!(on_menu_picked, |a, i| a
        .console_menu_picked(i.max(0) as usize));
    on!(on_menu_dismissed, |a| a.menu_dismissed());
    // CSV-диалог
    on!(on_csv_browse, |a| a.csv_browse());
    on!(on_csv_path_edited, |a, _t| a.csv_refresh(true));
    on!(on_csv_enc_selected, |a, _i| a.csv_refresh(true));
    on!(on_csv_delim_selected, |a, _i| a.csv_refresh(true));
    on!(on_csv_header_selected, |a, _i| a.csv_refresh(true));
    on!(on_csv_map_selected, |a, r, t| a.csv_map_selected(r, t));
    on!(on_csv_empty_null_toggled, |_a, _b| ());
    on!(on_csv_accept, |a| a.csv_accept());
    on!(on_csv_cancel, |a| a.csv_cancel());
    // закрытие окна
    {
        let a = app.clone();
        ui.window().on_close_requested(move || a.request_close());
    }
    let _ = MenuCtx::None;
}
