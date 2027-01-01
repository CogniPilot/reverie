//! One observer and receiving-turn exit publication belong to a terminal.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::watch;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Exit {
    Pending,
    Delivered,
    Unconfirmed,
}

pub(super) struct Observation {
    reading: AtomicBool,
    exit: watch::Sender<Exit>,
}

/// Settle on the turn that invokes the terminal exit callback.
/// Dropping the publication leaves the stop unconfirmed.
pub struct ExitPublication {
    observation: Arc<Observation>,
    settled: bool,
}

impl ExitPublication {
    pub fn settle(mut self, delivered: bool) {
        self.observation.exit.send_replace(if delivered {
            Exit::Delivered
        } else {
            Exit::Unconfirmed
        });
        self.settled = true;
    }
}

impl Drop for ExitPublication {
    fn drop(&mut self) {
        if !self.settled {
            self.observation.unconfirmed();
        }
    }
}

impl Observation {
    pub(super) fn new() -> Self {
        Self {
            reading: AtomicBool::new(false),
            exit: watch::channel(Exit::Pending).0,
        }
    }

    pub(super) fn begin(&self) -> bool {
        !self.reading.swap(true, Ordering::Relaxed)
    }

    pub(super) fn delivered(&self) -> bool {
        *self.exit.borrow() == Exit::Delivered
    }

    pub(super) fn acknowledge(&self) {
        self.exit.send_if_modified(|exit| {
            if *exit != Exit::Pending {
                return false;
            }
            *exit = Exit::Delivered;
            true
        });
    }

    pub(super) fn unconfirmed(&self) {
        self.exit.send_replace(Exit::Unconfirmed);
    }

    pub(super) async fn confirm(&self) -> bool {
        self.exit
            .subscribe()
            .wait_for(|status| *status != Exit::Pending)
            .await
            .is_ok_and(|status| *status == Exit::Delivered)
    }

    pub(super) fn publication(self: &Arc<Self>) -> ExitPublication {
        ExitPublication {
            observation: Arc::clone(self),
            settled: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test(flavor = "current_thread")]
    async fn exit_confirmation_requires_the_one_original_observer() {
        let original = Observation::new();
        let replacement = Observation::new();
        assert!(original.begin());
        assert!(!original.begin());
        replacement.acknowledge();
        assert!(
            tokio::time::timeout(Duration::from_millis(1), original.confirm())
                .await
                .is_err()
        );
        original.acknowledge();
        assert!(original.delivered());
        assert!(original.confirm().await);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_failed_exit_callback_never_confirms_the_stop() {
        let observation = Observation::new();
        observation.unconfirmed();
        observation.acknowledge();
        assert!(!observation.delivered());
        assert!(!observation.confirm().await);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_abandoned_publication_cannot_confirm_the_original_or_another_observer() {
        let original = Arc::new(Observation::new());
        let replacement = Arc::new(Observation::new());
        drop(original.publication());
        replacement.publication().settle(true);
        assert!(!original.confirm().await);
        assert!(replacement.confirm().await);
    }
}
