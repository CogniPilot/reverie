//! A native deadline stays live only while its original sender is retained.
use std::{future::Future, time::Duration};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

#[derive(Clone)]
pub struct Deadline {
    at: Instant,
    canceled: watch::Receiver<()>,
}

/// A native observation timer's original identity and deadline, without cancellation authority.
#[derive(Clone)]
pub struct ScheduledPane {
    id: u32,
    delay_ms: u64,
    deadline: Deadline,
}

impl ScheduledPane {
    pub fn id(&self) -> u32 {
        self.id
    }
    pub fn delay_ms(&self) -> u64 {
        self.delay_ms
    }
    pub fn into_parts(self) -> (u32, u64, Deadline) {
        (self.id, self.delay_ms, self.deadline)
    }
}

pub(crate) struct ObservationTimer {
    scheduled: ScheduledPane,
    // Dropping the original owner cancels every listener to this timer.
    _cancel: watch::Sender<()>,
}

impl ObservationTimer {
    pub(crate) fn start(id: u32, delay_ms: u64) -> Self {
        let (cancel, deadline) = Deadline::start(Duration::from_millis(delay_ms));
        Self {
            scheduled: ScheduledPane {
                id,
                delay_ms,
                deadline,
            },
            _cancel: cancel,
        }
    }
    pub(crate) fn id(&self) -> u32 {
        self.scheduled.id
    }
    pub(crate) fn scheduled(&self) -> ScheduledPane {
        self.scheduled.clone()
    }
    pub(crate) fn deadline(&self) -> Deadline {
        self.scheduled.deadline.clone()
    }
}

impl Deadline {
    pub fn start(delay: Duration) -> (watch::Sender<()>, Self) {
        let (cancel, canceled) = watch::channel(());
        (
            cancel,
            Self {
                at: Instant::now() + delay,
                canceled,
            },
        )
    }

    pub async fn wait(&self) -> bool {
        self.while_live(sleep_until(self.at)).await.is_some()
    }

    pub fn active(&self) -> bool {
        self.canceled.has_changed().is_ok()
    }

    pub async fn while_live<F: Future>(&self, work: F) -> Option<F::Output> {
        let mut canceled = self.canceled.clone();
        tokio::select! {
            biased;
            _ = canceled.changed() => None,
            output = work => Some(output),
        }
    }
}
