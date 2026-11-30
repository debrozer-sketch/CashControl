//! Рендер окна в PNG через программный рендерер (для проверки компоновки без дисплея).
//! cargo run --example shot -- <outdir>
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use dbviewer::{DbViewer, ViewerParams};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{EventLoopProxy, Platform, WindowAdapter};
use slint::{ComponentHandle, Model, PhysicalSize};

type Task = Box<dyn FnOnce() + Send>;
struct Q {
    q: Mutex<(VecDeque<Task>, bool)>,
    cv: Condvar,
}
struct Proxy(Arc<Q>);
impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        self.0.q.lock().unwrap().1 = true;
        self.0.cv.notify_all();
        Ok(())
    }
    fn invoke_from_event_loop(&self, event: Task) -> Result<(), slint::EventLoopError> {
        self.0.q.lock().unwrap().0.push_back(event);
        self.0.cv.notify_all();
        Ok(())
    }
}
thread_local! { static SHOT: RefCell<Option<String>> = const { RefCell::new(None) }; }
struct P {
    win: Rc<MinimalSoftwareWindow>,
    q: Arc<Q>,
}
impl Platform for P {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.win.clone())
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.q.clone())))
    }
    fn run_event_loop(&self) -> Result<(), slint::PlatformError> {
        let (w, h) = (1120usize, 700usize);
        loop {
            slint::platform::update_timers_and_animations();
            let tasks: Vec<Task> = {
                let mut g = self.q.q.lock().unwrap();
                if g.1 {
                    return Ok(());
                }
                g.0.drain(..).collect()
            };
            for t in tasks {
                t();
            }
            if SHOT.with(|s| s.borrow().is_some()) {
                self.win.request_redraw();
            }
            self.win.draw_if_needed(|r| {
                if let Some(path) = SHOT.with(|s| s.borrow_mut().take()) {
                    let mut buf = vec![PremultipliedRgbaColor::default(); w * h];
                    r.render(&mut buf, w);
                    let mut raw = Vec::with_capacity(w * h * 4);
                    for p in &buf {
                        raw.extend([p.red, p.green, p.blue, 255]);
                    }
                    std::fs::write(path, raw).unwrap();
                }
            });
            let g = self.q.q.lock().unwrap();
            let _ = self
                .q
                .cv
                .wait_timeout(g, Duration::from_millis(15))
                .unwrap();
        }
    }
}

struct Sleep(Rc<Cell<bool>>, bool, Rc<RefCell<Option<Waker>>>);
impl Future for Sleep {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0.get() {
            return Poll::Ready(());
        }
        *self.2.borrow_mut() = Some(cx.waker().clone());
        if !self.1 {
            self.1 = true;
            let (d, w) = (self.0.clone(), self.2.clone());
            slint::Timer::single_shot(Duration::from_millis(80), move || {
                d.set(true);
                if let Some(w) = w.borrow_mut().take() {
                    w.wake();
                }
            });
        }
        Poll::Pending
    }
}
async fn sleep() {
    Sleep(
        Rc::new(Cell::new(false)),
        false,
        Rc::new(RefCell::new(None)),
    )
    .await
}
async fn wait(cond: impl Fn() -> bool) {
    for _ in 0..200 {
        if cond() {
            return;
        }
        sleep().await;
    }
}
async fn shot(path: String) {
    SHOT.with(|s| *s.borrow_mut() = Some(path));
    slint::Timer::single_shot(Duration::ZERO, || {});
    for _ in 0..6 {
        sleep().await;
    }
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or("/tmp/shots".into());
    std::fs::create_dir_all(&out).unwrap();
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    win.set_size(PhysicalSize::new(1120, 700));
    let q = Arc::new(Q {
        q: Mutex::new((VecDeque::new(), false)),
        cv: Condvar::new(),
    });
    slint::platform::set_platform(Box::new(P {
        win: win.clone(),
        q,
    }))
    .unwrap();
    let dir = std::env::temp_dir().join("dbv_shot");
    std::fs::create_dir_all(&dir).unwrap();
    let viewer = DbViewer::new(ViewerParams {
        host: "127.0.0.1".into(),
        port: 54329,
        user: "postgres".into(),
        passwords: vec![],
        database: Some("postgres".into()),
        data_dir: dir,
        audit: None,
    })
    .unwrap();
    viewer.show().unwrap();
    let ui = viewer.window().clone_strong();
    slint::spawn_local(async move {
        eprintln!("flow start");
        wait(|| ui.get_table_items().row_count() > 1).await;
        shot(format!("{out}/1_start.raw")).await;
        let items = ui.get_table_items();
        if let Some(i) = (0..items.row_count()).find(|i| items.row_data(*i).unwrap().name == "ui_items") {
            ui.invoke_table_clicked(i as i32);
            wait(|| !ui.get_info_loading()).await;
            ui.invoke_table_activated(i as i32);
        }
        wait(|| ui.get_rows().row_count() > 0).await;
        ui.invoke_cell_pressed(2, 1, false, false);
        ui.invoke_cell_commit(1, 1, "изменено".into());
        sleep().await;
        shot(format!("{out}/2_table.raw")).await;
        ui.set_console_open(true);
        ui.set_editor_text("-- тест\nselect id, name, qty from public.ui_items\nwhere qty > 3 and name like 'row%' limit 10;".into());
        ui.invoke_editor_edited();
        ui.invoke_run();
        wait(|| ui.get_result_text().starts_with("Строк")).await;
        for _ in 0..8 { sleep().await; }
        shot(format!("{out}/3_console.raw")).await;
        slint::quit_event_loop().unwrap();
    })
    .unwrap();
    let r = slint::run_event_loop();
    eprintln!("loop ended {:?}", r);
}
