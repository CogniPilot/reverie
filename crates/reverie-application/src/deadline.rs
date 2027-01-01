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
