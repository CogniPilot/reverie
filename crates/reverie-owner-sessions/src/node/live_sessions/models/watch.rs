//! A slow endpoint never starts a second sweep or queues catch-up work.
use napi::{
    Status,
    bindgen_prelude::{Promise, spawn},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use std::time::Duration;
use tokio::{
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at},
};

const PERIOD: Duration = Duration::from_secs(20);
type Check = ThreadsafeFunction<(), Promise<()>, (), Status, false, true, 1>;

#[napi]
pub struct OfficeModelWatch(Option<JoinHandle<()>>);

async fn watch(check: Check) {
    let mut ticks = interval_at(Instant::now() + PERIOD, PERIOD);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        let Ok(done) = check.call_async_catch(()).await else {
            return;
        };
        // A failed check can recover on the next tick. The console reports
        // individual endpoint failures without terminating the clock.
        let _ = done.await;
    }
}

#[napi]
impl OfficeModelWatch {
    #[napi(constructor)]
    pub fn new(check: Check) -> Self {
        Self(Some(spawn(watch(check))))
    }

    #[napi(getter)]
    pub fn active(&self) -> bool {
        self.0.as_ref().is_some_and(|task| !task.is_finished())
    }

    #[napi]
    pub fn stop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

impl Drop for OfficeModelWatch {
    fn drop(&mut self) {
        self.stop();
    }
}
