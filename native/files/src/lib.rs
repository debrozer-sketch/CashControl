pub mod app;
pub mod bind;
pub mod conn;
pub mod demo;
pub mod editor;
pub mod fmt;
pub mod keys;
pub mod local;
pub mod mask;
pub mod ops;
pub mod pane;
pub mod path;
pub mod profiles;
pub mod queue;
pub mod sftp;
pub mod transfer;
pub mod vfs;

slint::include_modules!();

pub use app::{App, AppParams, Bootstrap};

use std::rc::Rc;

/// Окно файлового менеджера (две зоны со своими вкладками).
pub struct FileManager {
    win: MainWindow,
    pub app: Rc<App>,
}

impl FileManager {
    pub fn new(params: AppParams) -> Result<Self, slint::PlatformError> {
        let win = MainWindow::new()?;
        let mono = if cfg!(windows) {
            "Consolas"
        } else if cfg!(target_os = "macos") {
            "Menlo"
        } else {
            "DejaVu Sans Mono"
        };
        win.global::<Pal>().set_mono(mono.into());
        win.global::<Pal>().set_theme_name(params.theme.clone().into());
        win.invoke_apply_theme();
        let app = App::new(&win, params);
        Ok(FileManager { win, app })
    }
    pub fn window(&self) -> &MainWindow {
        &self.win
    }
    pub fn show(&self) -> Result<(), slint::PlatformError> {
        self.win.show()?;
        self.win.invoke_focus_main();
        Ok(())
    }
    pub fn run(self) -> Result<(), slint::PlatformError> {
        self.show()?;
        slint::run_event_loop()
    }
}
