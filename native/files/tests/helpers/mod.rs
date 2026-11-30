#![allow(dead_code)]
use slint::Model;
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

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
            slint::Timer::single_shot(Duration::from_millis(40), move || {
                d.set(true);
                if let Some(w) = w.borrow_mut().take() {
                    w.wake();
                }
            });
        }
        Poll::Pending
    }
}
pub async fn sleep() {
    Sleep(
        Rc::new(Cell::new(false)),
        false,
        Rc::new(RefCell::new(None)),
    )
    .await
}
pub async fn wait(what: &str, cond: impl Fn() -> bool) {
    for _ in 0..500 {
        if cond() {
            return;
        }
        sleep().await;
    }
    panic!("таймаут ожидания: {what}");
}

pub fn key(k: slint::platform::Key) -> String {
    char::from(k).to_string()
}

pub fn names(rows: &slint::ModelRc<ccfiles::FileRow>) -> Vec<String> {
    (0..rows.row_count())
        .map(|i| rows.row_data(i).unwrap().name.to_string())
        .collect()
}

static INIT: std::sync::Once = std::sync::Once::new();
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Платформа Slint — глобальна для процесса; окна живут в потоке теста, поэтому тесты идут по очереди.
pub fn init() -> std::sync::MutexGuard<'static, ()> {
    let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    INIT.call_once(i_slint_backend_testing::init_integration_test_with_system_time);
    g
}
