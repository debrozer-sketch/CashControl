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

use ccfiles::{AppParams, FileManager};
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
        let (w, h) = (1360usize, 820usize);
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
    win.set_size(PhysicalSize::new(1360, 820));
    let q = Arc::new(Q {
        q: Mutex::new((VecDeque::new(), false)),
        cv: Condvar::new(),
    });
    slint::platform::set_platform(Box::new(P {
        win: win.clone(),
        q,
    }))
    .unwrap();
    let dir = std::env::temp_dir().join("ccf_shot");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let work = dir.join("work");
    for d in ["left/logs", "left/config", "left/storage", "right"] {
        std::fs::create_dir_all(work.join(d)).unwrap();
    }
    for (f, n) in [
        ("left/README.txt", 2480usize),
        ("left/cashdesk.toml", 8420),
        ("left/pos.log", 120_000),
        ("left/.env", 80),
        ("left/receipts.db", 3_200_000),
        ("right/report-2025.csv", 45_000),
    ] {
        std::fs::write(work.join(f), vec![b'x'; n]).unwrap();
    }
    let mut params = AppParams::new(dir.join("data"));
    params.restore_session = false;
    let fm = FileManager::new(params).unwrap();
    fm.show().unwrap();
    let ui = fm.window().clone_strong();
    let app = fm.app.clone();
    let left = work.join("left").to_string_lossy().to_string();
    let right = work.join("right").to_string_lossy().to_string();
    slint::spawn_local(async move {
        wait(|| ui.get_left_rows().row_count() > 0).await;
        ui.invoke_path_submitted(0, left.clone().into());
        ui.invoke_path_submitted(1, right.into());
        wait(|| ui.get_left_rows().row_count() > 5).await;
        // вкладки: ещё локальная слева, демо-сервер справа
        ui.invoke_tab_new(0);
        let pid = app
            .st
            .borrow()
            .profiles
            .list
            .iter()
            .find(|p| p.name.contains("Касса-1"))
            .map(|p| p.id.clone())
            .unwrap();
        app.open_profile(1, &pid);
        for _ in 0..15 {
            sleep().await;
        }
        ui.invoke_tab_activate(0, 0);
        ui.invoke_zone_activated(0);
        ui.invoke_row_clicked(0, 2, false, false);
        ui.invoke_row_clicked(0, 5, true, false);
        ui.invoke_row_clicked(0, 6, true, false);
        for _ in 0..8 {
            sleep().await;
        }
        shot(format!("{out}/1_zones.raw")).await;
        // очередь + копирование на демо-сервер
        ui.set_queue_open(true);
        ui.invoke_row_clicked(0, 3, false, false);
        ui.invoke_key(
            char::from(slint::platform::Key::F5).to_string().into(),
            false,
            false,
            false,
            true,
        );
        for _ in 0..4 {
            sleep().await;
        }
        shot(format!("{out}/2_copy.raw")).await;
        ui.invoke_copy_result(true);
        for _ in 0..20 {
            sleep().await;
        }
        shot(format!("{out}/3_queue.raw")).await;
        ui.invoke_connection_menu(1, 900.0, 90.0);
        for _ in 0..6 {
            sleep().await;
        }
        slint::quit_event_loop().unwrap();
    })
    .unwrap();
    let r = slint::run_event_loop();
    eprintln!("loop ended {:?}", r);
}
