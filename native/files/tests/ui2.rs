//! Сессия (вкладки сохраняются/восстанавливаются) и большие каталоги.
mod helpers;
use helpers::*;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use ccfiles::{AppParams, FileManager};
use slint::{ComponentHandle, Model};

fn run_loop(limit: u64, failed: Rc<RefCell<Option<String>>>) {
    let f2 = failed.clone();
    slint::Timer::single_shot(Duration::from_secs(limit), move || {
        *f2.borrow_mut() = Some("общий таймаут".into());
        let _ = slint::quit_event_loop();
    });
    slint::run_event_loop().unwrap();
    assert!(failed.borrow().is_none(), "{:?}", failed.borrow());
}

fn session_roundtrip_restores_tabs_in_both_zones() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let w = work.path().to_string_lossy().to_string();
    std::fs::create_dir_all(format!("{w}/a")).unwrap();
    std::fs::create_dir_all(format!("{w}/b")).unwrap();
    std::fs::write(format!("{w}/a/one.txt"), "1").unwrap();
    std::fs::write(
        data.path().join("profiles.json"),
        r#"[{"id":"demo1","name":"Касса-1","kind":"demo","host":"demo-1","port":22,"user":"tc","auth":"password","key_path":"","start_dir":"","favorites":[]}]"#,
    )
    .unwrap();
    let sess = serde_json::json!({
        "zones": [
            [{"profile": null, "path": format!("{w}/a"), "sort": "size", "asc": false, "show_hidden": true, "filter": "txt"},
             {"profile": "demo1", "path": "/home/tc/crystal-cash/logs", "sort": "name", "asc": true}],
            [{"profile": null, "path": format!("{w}/b")}]
        ],
        "active": [1, 0],
        "active_zone": 1,
        "split": 0.35
    });
    std::fs::write(data.path().join("session.json"), sess.to_string()).unwrap();
    let mut params = AppParams::new(data.path().to_path_buf());
    params.demo_profiles = false;
    let fm = FileManager::new(params).unwrap();
    fm.show().unwrap();
    let ui = fm.window().clone_strong();
    let app = fm.app.clone();
    let dp = data.path().to_path_buf();
    slint::spawn_local(async move {
        wait("восстановление", || {
            ui.get_left_tabs().row_count() == 2 && ui.get_right_tabs().row_count() == 1
        })
        .await;
        assert!(
            (ui.get_split() - 0.35).abs() < 0.001,
            "положение разделителя"
        );
        assert_eq!(ui.get_active_zone(), 1);
        // активная вкладка левой зоны — демо (индекс 1), в ней сохранённый путь
        assert_eq!(ui.get_left_tab_current(), 1);
        wait("демо-листинг", || {
            ui.get_left_view().path.contains("crystal-cash/logs")
                && ui.get_left_rows().row_count() > 1
        })
        .await;
        assert_eq!(ui.get_left_view().source_kind, 2);
        // локальная вкладка левой: сортировка, скрытые и фильтр восстановились
        ui.invoke_tab_activate(0, 0);
        wait("локальная", || {
            names(&ui.get_left_rows()).contains(&"one.txt".to_string())
        })
        .await;
        assert!(ui.get_left_view().show_hidden);
        assert_eq!(ui.get_left_view().sort_col, 1);
        assert!(!ui.get_left_view().sort_asc);
        assert!(ui.get_left_view().filter_active);
        assert_eq!(ui.get_left_filter(), "txt");
        // сохранение пишет актуальное состояние
        ui.invoke_tab_activate(0, 1);
        app.save_session_now();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dp.join("session.json")).unwrap())
                .unwrap();
        assert_eq!(v["zones"][0].as_array().unwrap().len(), 2);
        assert_eq!(v["zones"][0][1]["profile"], "demo1");
        assert_eq!(v["active"][0], 1);
        assert_eq!(
            v["active_zone"], 0,
            "активация вкладки левой зоны делает активной левую зону"
        );
        slint::quit_event_loop().unwrap();
    })
    .unwrap();
    run_loop(60, Rc::new(RefCell::new(None)));
}

fn large_directory_loads_and_navigates_fast() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let big = work.path().join("big");
    std::fs::create_dir_all(&big).unwrap();
    for i in 0..20_000 {
        std::fs::write(big.join(format!("file_{i:05}.dat")), b"x").unwrap();
    }
    let mut params = AppParams::new(data.path().to_path_buf());
    params.restore_session = false;
    params.demo_profiles = false;
    let fm = FileManager::new(params).unwrap();
    fm.show().unwrap();
    let ui = fm.window().clone_strong();
    let bp = big.to_string_lossy().to_string();
    slint::spawn_local(async move {
        wait("старт", || ui.get_left_rows().row_count() > 0).await;
        let t0 = Instant::now();
        ui.invoke_path_submitted(0, bp.into());
        wait("20000 файлов", || {
            ui.get_left_rows().row_count() == 20_001
        })
        .await;
        let load = t0.elapsed();
        // навигация и выделение на большом списке
        let t1 = Instant::now();
        for _ in 0..50 {
            assert!(ui.invoke_key(
                key(slint::platform::Key::DownArrow).into(),
                false,
                true,
                false,
                true
            ));
        }
        assert!(
            ui.get_left_view().selected_summary.contains("50 объектов"),
            "{}",
            ui.get_left_view().selected_summary
        );
        assert!(ui.invoke_key(
            key(slint::platform::Key::End).into(),
            false,
            false,
            false,
            true
        ));
        assert_eq!(ui.get_left_view().cursor_row, 20_000);
        assert!(ui.invoke_key("f".into(), false, false, false, true));
        assert!(ui.invoke_key("i".into(), false, false, false, true));
        let nav = t1.elapsed();
        eprintln!("PERF load={load:?} nav(50 shift-down + end + type-ahead)={nav:?}");
        assert!(load < Duration::from_secs(8), "загрузка 20k: {load:?}");
        assert!(nav < Duration::from_secs(8), "навигация: {nav:?}");
        slint::quit_event_loop().unwrap();
    })
    .unwrap();
    run_loop(90, Rc::new(RefCell::new(None)));
}

fn favorites_dirsize_and_swap() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let w = work.path().to_string_lossy().to_string();
    std::fs::create_dir_all(format!("{w}/proj/deep")).unwrap();
    std::fs::write(format!("{w}/proj/a.bin"), vec![1u8; 3000]).unwrap();
    std::fs::write(format!("{w}/proj/deep/b.bin"), vec![1u8; 2000]).unwrap();
    std::fs::create_dir_all(format!("{w}/other")).unwrap();
    let mut params = AppParams::new(data.path().to_path_buf());
    params.restore_session = false;
    params.demo_profiles = false;
    let fm = FileManager::new(params).unwrap();
    fm.show().unwrap();
    let ui = fm.window().clone_strong();
    let dp = data.path().to_path_buf();
    slint::spawn_local(async move {
        wait("старт", || ui.get_left_rows().row_count() > 0).await;
        ui.invoke_path_submitted(0, w.clone().into());
        ui.invoke_path_submitted(1, format!("{w}/other").into());
        wait("корень", || {
            names(&ui.get_left_rows()).contains(&"proj".to_string())
        })
        .await;
        // размер папки: Ctrl+Space, значение появляется в колонке «Размер»
        let i = names(&ui.get_left_rows())
            .iter()
            .position(|n| n == "proj")
            .unwrap();
        assert_eq!(ui.get_left_rows().row_data(i).unwrap().size, "‹папка›");
        ui.invoke_row_clicked(0, i as i32, false, false);
        assert!(ui.invoke_key(" ".into(), true, false, false, true));
        wait("размер", || {
            ui.get_left_rows()
                .row_data(i)
                .map(|r| r.size != "‹папка›")
                .unwrap_or(false)
        })
        .await;
        assert_eq!(ui.get_left_rows().row_data(i).unwrap().size, "4.88 КБ");
        // избранное: Ctrl+D добавляет текущую папку, меню показывает её и переходит
        assert!(ui.invoke_key("d".into(), true, false, false, true));
        let fav: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dp.join("favorites.json")).unwrap())
                .unwrap();
        // Пути в модели нормализованы (прямые слэши) — на Windows тоже.
        assert_eq!(fav["local"][0], ccfiles::path::normalize(&w));
        ui.invoke_path_submitted(0, format!("{w}/proj").into());
        wait("перешли", || {
            ui.get_left_view().path.ends_with("/proj")
        })
        .await;
        ui.invoke_favorites_menu(0, 10.0, 10.0);
        assert!(ui.get_menu_open());
        assert_eq!(
            ui.get_menu_items().row_data(0).unwrap().text,
            ccfiles::path::normalize(&w)
        );
        ui.invoke_menu_picked(0);
        wait("через избранное", || {
            ui.get_left_view().path == w.as_str()
                || ui.get_left_view().path == ccfiles::path::normalize(&w)
        })
        .await;
        // поменять зоны местами
        let (l, r) = (
            ui.get_left_view().path.to_string(),
            ui.get_right_view().path.to_string(),
        );
        ui.invoke_swap_panes();
        assert_eq!(ui.get_left_view().path.to_string(), r);
        assert_eq!(ui.get_right_view().path.to_string(), l);
        // Backspace поднимает на уровень выше и ставит курсор на папку, из которой вышли
        ui.invoke_path_submitted(1, format!("{w}/proj/deep").into());
        wait("глубоко", || {
            ui.get_right_view().path.ends_with("/deep")
        })
        .await;
        ui.invoke_zone_activated(1);
        assert!(ui.invoke_key(
            key(slint::platform::Key::Backspace).into(),
            false,
            false,
            false,
            true
        ));
        wait("вверх", || ui.get_right_view().path.ends_with("/proj")).await;
        let rows = ui.get_right_rows();
        let cur = (0..rows.row_count())
            .find(|i| rows.row_data(*i).unwrap().cursor)
            .unwrap();
        assert_eq!(
            rows.row_data(cur).unwrap().name,
            "deep",
            "курсор на папке, из которой вышли"
        );
        slint::quit_event_loop().unwrap();
    })
    .unwrap();
    run_loop(60, Rc::new(RefCell::new(None)));
}

// платформа Slint привязана к потоку, поэтому сценарии идут последовательно в одном тесте
#[test]
fn session_and_large_directory() {
    let _guard = init();
    session_roundtrip_restores_tabs_in_both_zones();
    large_directory_loads_and_navigates_fast();
    favorites_dirsize_and_swap();
}
