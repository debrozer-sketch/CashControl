pub mod app;
pub mod bind;
pub mod console;
pub mod consolectl;
pub mod consts;
pub mod csv_dlg;
pub mod csv_io;
pub mod db;
pub mod format;
pub mod grid;
pub mod panel;
pub mod settings;
pub mod sql;
pub mod tables;
pub mod value;
slint::include_modules!();

pub use app::{AuditEvent, AuditFn, ViewerParams};

use std::rc::Rc;

/// Окно «PostgreSQL клиент» (аналог `PostgresToolWindow`).
pub struct DbViewer {
    win: ViewerWindow,
    #[allow(dead_code)]
    app: Rc<app::App>,
}

impl DbViewer {
    pub fn new(params: ViewerParams) -> Result<Self, slint::PlatformError> {
        let win = ViewerWindow::new()?;
        let mono = if cfg!(windows) {
            "Consolas"
        } else if cfg!(target_os = "macos") {
            "Menlo"
        } else {
            "DejaVu Sans Mono"
        };
        win.global::<Pal>().set_mono(mono.into());
        let app = app::App::new(&win, params);
        Ok(DbViewer { win, app })
    }
    pub fn window(&self) -> &ViewerWindow {
        &self.win
    }
    /// Показать окно и начать подключение.
    pub fn show(&self) -> Result<(), slint::PlatformError> {
        self.win.show()?;
        self.app.start();
        Ok(())
    }
    pub fn run(self) -> Result<(), slint::PlatformError> {
        self.show()?;
        slint::run_event_loop()
    }
}
