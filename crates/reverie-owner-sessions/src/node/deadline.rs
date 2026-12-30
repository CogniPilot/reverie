use napi::{
    Status,
    bindgen_prelude::spawn,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use napi_derive::napi;
use std::time::Duration;
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

// Background deadlines allow shutdown. An ordinary pending state save keeps
// the console alive until delivery or explicit cancellation.
pub(super) type DeadlineListener<const WEAK: bool = true> =
    ThreadsafeFunction<(), (), (), Status, false, WEAK>;

#[derive(Clone)]
pub(super) struct Deadline {
    at: Instant,
    canceled: watch::Receiver<()>,
}

impl Deadline {
    pub(super) fn start(delay: Duration) -> (watch::Sender<()>, Self) {
        let (cancel, canceled) = watch::channel(());
        (
            cancel,
            Self {
                at: Instant::now() + delay,
                canceled,
            },
        )
    }

    pub(super) async fn wait(&self) -> bool {
        self.while_live(sleep_until(self.at)).await.is_some()
    }

    pub(super) fn earlier_by(&self, offset: Duration) -> Option<Self> {
        Some(Self {
            at: self.at.checked_sub(offset)?,
            canceled: self.canceled.clone(),
        })
    }

    pub(super) fn active(&self) -> bool {
        self.canceled.has_changed().is_ok()
    }

    pub(super) async fn while_live<F: Future>(&self, work: F) -> Option<F::Output> {
        let mut canceled = self.canceled.clone();
        tokio::select! {
            biased;
            _ = canceled.changed() => None,
            output = work => Some(output),
        }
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
