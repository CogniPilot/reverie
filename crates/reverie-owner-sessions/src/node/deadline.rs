use napi::{
    Status,
    bindgen_prelude::spawn,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use napi_derive::napi;
use reverie_application::deadline::Deadline as NativeDeadline;
use std::time::Duration;
use tokio::sync::watch;

// An ordinary pending state save can keep the console alive until delivery.
pub(super) type DeadlineListener<const WEAK: bool = true> =
    ThreadsafeFunction<(), (), (), Status, false, WEAK>;

#[derive(Clone)]
pub(super) struct Deadline(NativeDeadline);

impl Deadline {
    pub(super) fn from_core(deadline: NativeDeadline) -> Self {
        Self(deadline)
    }

    pub(super) fn start(delay: Duration) -> (watch::Sender<()>, Self) {
        let (cancel, deadline) = NativeDeadline::start(delay);
        (cancel, Self(deadline))
    }

    pub(super) async fn wait(&self) -> bool {
        self.0.wait().await
    }

    pub(super) fn active(&self) -> bool {
        self.0.active()
    }

    pub(super) async fn while_live<F: Future>(&self, work: F) -> Option<F::Output> {
        self.0.while_live(work).await
    }

    pub(super) fn listen<const WEAK: bool>(self, listener: DeadlineListener<WEAK>) {
        drop(spawn(async move {
            if self.wait().await {
                let _ = listener.call((), ThreadsafeFunctionCallMode::NonBlocking);
            }
        }));
    }
}

/// The console receives the exact attempt, while the native owner retains cancellation.
#[napi]
pub struct OfficePaneDeadline {
    id: u32,
    delay_ms: u64,
    deadline: Option<Deadline>,
}

impl OfficePaneDeadline {
    pub(super) fn from_dialog(
        scheduled: reverie_application::office_sessions::dialog_watch::ScheduledDialog,
    ) -> Self {
        let (id, delay_ms, deadline) = scheduled.into_parts();
        Self {
            id,
            delay_ms,
            deadline: Some(Deadline::from_core(deadline)),
        }
    }
    pub(super) fn from_sweep(
        sweep: reverie_application::office_sessions::composer_sweep::ScheduledSweep,
    ) -> Self {
        let (id, delay_ms, deadline) = sweep.into_parts();
        Self {
            id,
            delay_ms,
            deadline: Some(Deadline::from_core(deadline)),
        }
    }

    pub(super) fn start(id: u32, delay_ms: u64) -> (watch::Sender<()>, Self) {
        let (cancel, deadline) = Deadline::start(Duration::from_millis(delay_ms));
        (
            cancel,
            Self {
                id,
                delay_ms,
                deadline: Some(deadline),
            },
        )
    }
}

#[napi]
impl OfficePaneDeadline {
    #[napi(getter)]
    pub fn id(&self) -> u32 {
        self.id
    }

    #[napi(getter)]
    pub fn delay_ms(&self) -> f64 {
        self.delay_ms as f64
    }

    #[napi]
    pub fn listen(&mut self, on_elapsed: DeadlineListener) {
        if let Some(deadline) = self.deadline.take() {
            deadline.listen(on_elapsed);
        }
    }
}
