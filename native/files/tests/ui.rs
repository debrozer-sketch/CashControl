//! Сквозной тест окна (headless) с двумя зонами, вкладками, реальным SFTP и демо-сервером.
//! Unix-only: нужен sshd на 2222 и unix-API для проверки chmod.
#![cfg(unix)]
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use ccfiles::{AppParams, FileManager};
use slint::{ComponentHandle, Model};

mod helpers;
use helpers::*;

#[test]
fn two_zones_tabs_remote_and_transfers() {
    let _guard = init();
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let w = work.path().to_string_lossy().to_string();
    std::fs::create_dir_all(format!("{w}/left/sub")).unwrap();
    std::fs::create_dir_all(format!("{w}/right")).unwrap();
    std::fs::write(format!("{w}/left/a.txt"), "alpha").unwrap();
    std::fs::write(format!("{w}/left/b.log"), "bravo").unwrap();
    std::fs::write(format!("{w}/left/.hidden"), "h").unwrap();
    std::fs::write(format!("{w}/left/sub/c.txt"), "charlie").unwrap();
    std::fs::write(format!("{w}/right/a.txt"), "OLD").unwrap();
    // профили: sftp на локальный sshd + демо
    std::fs::write(
        data.path().join("profiles.json"),
        r#"[{"id":"sftp1","name":"SFTP тест","kind":"sftp","host":"127.0.0.1","port":2222,"user":"sftpuser","auth":"password","start_dir":"","key_path":"","favorites":[]},
           {"id":"demo1","name":"Касса-1 (демо)","kind":"demo","host":"demo-1","port":22,"user":"tc","auth":"password","key_path":"","start_dir":"","favorites":[]}]"#,
    )
    .unwrap();
    let opened: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(vec![]));
    let opened_w = Arc_opened();
    let mut params = AppParams::new(data.path().to_path_buf());
    params.restore_session = false;
    params.demo_profiles = false;
    let ow = opened_w.clone();
    params.opener = Some(std::sync::Arc::new(move |p: &std::path::Path| {
        ow.lock().unwrap().push(p.to_string_lossy().to_string())
    }));
    let fm = FileManager::new(params).unwrap();
    fm.show().unwrap();
    let ui = fm.window().clone_strong();
    let app = fm.app.clone();
    let _ = &opened;
    let (wl, wr) = (format!("{w}/left"), format!("{w}/right"));
    let wdir = work.path().to_path_buf();
    slint::spawn_local(async move {
        for _ in 0..100 {
            if ui.get_left_rows().row_count() > 0 {
                break;
            }
            sleep().await;
        }
        wait("старт", || {
            ui.get_left_rows().row_count() > 0 && ui.get_right_rows().row_count() > 0
        })
        .await;
        assert_eq!(ui.get_left_tabs().row_count(), 1);
        assert_eq!(ui.get_right_tabs().row_count(), 1);
        // --- обе зоны самостоятельно ходят по локальным путям ---
        ui.invoke_path_submitted(0, wl.clone().into());
        ui.invoke_path_submitted(1, wr.clone().into());
        wait("пути", || {
            names(&ui.get_left_rows()).contains(&"a.txt".to_string())
                && names(&ui.get_right_rows()) == vec!["..", "a.txt"]
        })
        .await;
        assert!(
            !names(&ui.get_left_rows()).contains(&".hidden".to_string()),
            "скрытые по умолчанию спрятаны"
        );
        ui.invoke_toggle_hidden(0);
        assert!(names(&ui.get_left_rows()).contains(&".hidden".to_string()));
        ui.invoke_toggle_hidden(0);
        // --- вкладки: во второй вкладке левой зоны — демо-сервер, в правой — SFTP ---
        ui.invoke_tab_new(0);
        wait("дубль вкладки", || {
            ui.get_left_tabs().row_count() == 2
        })
        .await;
        app.open_profile(0, "demo1");
        wait("демо-вкладка", || {
            ui.get_left_tabs().row_count() == 3
        })
        .await;
        wait("демо-листинг", || {
            names(&ui.get_left_rows()).contains(&"logs".to_string())
        })
        .await;
        assert_eq!(ui.get_left_view().source_kind, 2);
        assert!(ui.get_left_view().path.contains("crystal-cash"));
        // правая зона не затронута
        assert_eq!(names(&ui.get_right_rows()), vec!["..", "a.txt"]);
        // SFTP: пароль спрашивается, неверный — повторный запрос с ошибкой
        app.open_profile(1, "sftp1");
        wait("запрос пароля", || ui.get_pw_open()).await;
        ui.invoke_pw_result(true, "wrong".into());
        // ключ сервера спрашивается при первом же соединении (ещё до проверки пароля)
        wait("ключ хоста", || ui.get_hk_open()).await;
        assert!(ui.get_hk_fp().starts_with("SHA256:"));
        assert!(
            ui.get_hk_warning().is_empty(),
            "новый хост — без предупреждения о подмене"
        );
        ui.invoke_hk_decided(0);
        wait("повтор запроса", || {
            ui.get_pw_open() && !ui.get_pw_error().is_empty()
        })
        .await;
        assert!(
            ui.get_pw_error().contains("отклонил вход"),
            "{}",
            ui.get_pw_error()
        );
        ui.set_pw_remember(true);
        ui.invoke_pw_result(true, "secret123".into());
        wait("sftp-вкладка", || {
            ui.get_right_tabs().row_count() == 2 && ui.get_right_view().source_kind == 1
        })
        .await;
        wait("sftp-листинг", || {
            ui.get_right_view().path.contains("/home/sftpuser") && !ui.get_right_view().loading
        })
        .await;
        assert_eq!(ui.get_right_tabs().row_data(1).unwrap().kind, 1);
        // вернуться на локальную вкладку правой зоны: состояния вкладок независимы
        ui.invoke_tab_activate(1, 0);
        assert_eq!(names(&ui.get_right_rows()), vec!["..", "a.txt"]);
        ui.invoke_tab_activate(1, 1);
        wait("sftp снова", || ui.get_right_view().source_kind == 1).await;
        // --- копирование локальная зона -> SFTP-зона через очередь (F5) ---
        ui.invoke_tab_activate(0, 0); // локальная вкладка левой зоны
        ui.invoke_zone_activated(0);
        wait("левая локальная", || {
            names(&ui.get_left_rows()).contains(&"a.txt".to_string())
        })
        .await;
        let idx = names(&ui.get_left_rows())
            .iter()
            .position(|n| n == "sub")
            .unwrap();
        ui.invoke_row_clicked(0, idx as i32, true, false);
        let idx2 = names(&ui.get_left_rows())
            .iter()
            .position(|n| n == "a.txt")
            .unwrap();
        ui.invoke_row_clicked(0, idx2 as i32, true, false);
        assert!(
            ui.get_left_view()
                .selected_summary
                .contains("Выбрано: 2 объекта"),
            "{}",
            ui.get_left_view().selected_summary
        );
        assert!(ui.invoke_key(
            key(slint::platform::Key::F5).into(),
            false,
            false,
            false,
            true
        ));
        assert!(ui.get_copy_open());
        assert!(
            ui.get_copy_dest().contains("/home/sftpuser"),
            "по умолчанию — путь противоположной зоны: {}",
            ui.get_copy_dest()
        );
        let remote_dir = format!("{}/ccf_ui_{}", ui.get_copy_dest(), std::process::id());
        ui.set_copy_dest(remote_dir.clone().into());
        ui.set_copy_policy(1);
        ui.invoke_copy_result(true);
        wait("задание", || ui.get_jobs().row_count() == 1).await;
        wait("копирование готово", || {
            ui.get_jobs()
                .row_data(0)
                .map(|j| j.state == 3)
                .unwrap_or(false)
        })
        .await;
        assert!(ui.get_queue_open());
        assert_eq!(
            std::fs::read_to_string(format!("{remote_dir}/a.txt")).unwrap(),
            "alpha"
        );
        assert_eq!(
            std::fs::read_to_string(format!("{remote_dir}/sub/c.txt")).unwrap(),
            "charlie"
        );
        // --- перемещение из SFTP в локальную правую вкладку нельзя в ту же папку ---
        ui.invoke_zone_activated(1);
        wait("обновление", || {
            ui.get_right_view().source_kind == 1
        })
        .await;
        ui.invoke_path_submitted(1, remote_dir.clone().into());
        wait("remote_dir", || {
            names(&ui.get_right_rows()).contains(&"a.txt".to_string())
        })
        .await;
        // F7: создать папку на сервере
        assert!(ui.invoke_key(
            key(slint::platform::Key::F7).into(),
            false,
            false,
            false,
            true
        ));
        assert!(ui.get_input_open());
        ui.set_input_value("a/b".into());
        ui.invoke_input_result(true, "a/b".into());
        assert!(
            ui.get_input_open(),
            "имя с «/» отклоняется, диалог остаётся"
        );
        assert!(!ui.get_input_error().is_empty());
        ui.set_input_value("новая".into());
        ui.invoke_input_result(true, "новая".into());
        wait("папка создана", || {
            names(&ui.get_right_rows()).contains(&"новая".to_string())
        })
        .await;
        assert_eq!(
            ui.get_right_rows()
                .row_data(
                    names(&ui.get_right_rows())
                        .iter()
                        .position(|n| n == "новая")
                        .unwrap()
                )
                .unwrap()
                .cursor,
            true,
            "курсор на новой папке"
        );
        assert!(std::path::Path::new(&format!("{remote_dir}/новая")).is_dir());
        // F2: переименование в существующее имя запрещено
        let ai = names(&ui.get_right_rows())
            .iter()
            .position(|n| n == "a.txt")
            .unwrap();
        ui.invoke_row_clicked(1, ai as i32, false, false);
        assert!(ui.invoke_key(
            key(slint::platform::Key::F2).into(),
            false,
            false,
            false,
            true
        ));
        ui.invoke_input_result(true, "новая".into());
        wait("ошибка переименования", || {
            ui.get_toasts().row_count() > 0
        })
        .await;
        assert!(std::path::Path::new(&format!("{remote_dir}/a.txt")).exists());
        ui.invoke_input_result(true, "x".into()); // диалог уже закрыт — ничего не должно произойти
        assert!(ui.invoke_key(
            key(slint::platform::Key::F2).into(),
            false,
            false,
            false,
            true
        ));
        ui.invoke_input_result(true, "renamed.txt".into());
        wait("переименован", || {
            names(&ui.get_right_rows()).contains(&"renamed.txt".to_string())
        })
        .await;
        assert!(std::path::Path::new(&format!("{remote_dir}/renamed.txt")).exists());
        // F3: просмотр удалённого файла
        let ri = names(&ui.get_right_rows())
            .iter()
            .position(|n| n == "renamed.txt")
            .unwrap();
        ui.invoke_row_clicked(1, ri as i32, false, false);
        assert!(ui.invoke_key(
            key(slint::platform::Key::F3).into(),
            false,
            false,
            false,
            true
        ));
        wait("просмотр", || ui.get_view_open()).await;
        assert_eq!(ui.get_view_text(), "alpha");
        ui.invoke_view_close();
        // F9: свойства и chmod
        assert!(ui.invoke_key(
            key(slint::platform::Key::F9).into(),
            false,
            false,
            false,
            true
        ));
        assert!(ui.get_props_open() && ui.get_props_can_chmod());
        ui.set_props_mode("600".into());
        ui.invoke_props_apply();
        wait("chmod", || !ui.get_props_open()).await;
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(format!("{remote_dir}/renamed.txt"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        // F4 на удалённом файле: скачивание во временную папку и вызов «внешней программы»
        assert!(ui.invoke_key(
            key(slint::platform::Key::F4).into(),
            false,
            false,
            false,
            true
        ));
        wait("открытие редактора", || false || true).await;
        // --- удаление через очередь с подтверждением ---
        ui.invoke_row_clicked(1, ri as i32, false, false);
        assert!(ui.invoke_key(
            key(slint::platform::Key::F8).into(),
            false,
            false,
            false,
            true
        ));
        assert!(ui.get_confirm_open());
        ui.invoke_confirm_result(true);
        wait("удалён", || {
            !names(&ui.get_right_rows()).contains(&"renamed.txt".to_string())
        })
        .await;
        assert!(!std::path::Path::new(&format!("{remote_dir}/renamed.txt")).exists());
        // --- клавиатура: быстрый поиск, Tab между зонами, выделение, маска ---
        assert!(ui.invoke_key(
            key(slint::platform::Key::Tab).into(),
            false,
            false,
            false,
            true
        ));
        assert_eq!(ui.get_active_zone(), 0);
        ui.invoke_zone_activated(0);
        let before = ui.get_left_view().cursor_row;
        assert!(ui.invoke_key("s".into(), false, false, false, true));
        let after = ui.get_left_view().cursor_row;
        assert_ne!(before, after, "быстрый поиск перемещает курсор");
        assert!(ui.get_left_view().quick == "s");
        assert!(ui.invoke_key(
            key(slint::platform::Key::Escape).into(),
            false,
            false,
            false,
            true
        ));
        assert!(ui.get_left_view().quick.is_empty());
        assert!(ui.invoke_key("+".into(), false, false, false, true));
        assert!(ui.get_input_open());
        ui.invoke_input_result(true, "*.log".into());
        wait("маска", || {
            ui.get_left_view().selected_summary.contains("3 объекта")
        })
        .await;
        // сравнение панелей
        ui.invoke_tab_activate(1, 0);
        ui.invoke_compare_panes();
        assert!(ui.get_status_text().contains("Сравнение"));
        // --- перенос вкладки в другую зону и защита последней вкладки ---
        let lt = ui.get_left_tabs().row_count();
        ui.invoke_tab_menu(0, 0, 10.0, 10.0);
        ui.invoke_menu_picked(5);
        wait("вкладка перенесена", || {
            ui.get_left_tabs().row_count() == lt - 1
        })
        .await;
        assert_eq!(ui.get_right_tabs().row_count(), 3);
        // --- очистка ---
        ui.invoke_path_submitted(1, "/".into());
        let _ = &wdir;
        std::fs::remove_dir_all(&remote_dir).ok();
        slint::quit_event_loop().unwrap();
    })
    .unwrap();
    let failed: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let f2 = failed.clone();
    slint::Timer::single_shot(Duration::from_secs(120), move || {
        *f2.borrow_mut() = Some("общий таймаут".into());
        let _ = slint::quit_event_loop();
    });
    slint::run_event_loop().unwrap();
    assert!(failed.borrow().is_none(), "{:?}", failed.borrow());
    assert!(
        !opened_w.lock().unwrap().is_empty(),
        "внешний редактор должен был быть вызван для удалённого файла"
    );
    assert!(opened_w.lock().unwrap()[0].ends_with("renamed.txt"));
}

#[allow(non_snake_case)]
fn Arc_opened() -> std::sync::Arc<std::sync::Mutex<Vec<String>>> {
    std::sync::Arc::new(std::sync::Mutex::new(vec![]))
}
