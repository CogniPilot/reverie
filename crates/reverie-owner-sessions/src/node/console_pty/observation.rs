//! The one Office observer for direct PTY output and its settled exit.
use super::OfficeDirectPtyExit;
use napi::{
    Error, Result, Status,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{oneshot, watch};

pub(super) type DirectPtyExitCallback =
    ThreadsafeFunction<OfficeDirectPtyExit, (), OfficeDirectPtyExit, Status, false>;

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

impl Observation {
    pub(super) fn new() -> Self {
        Self {
            reading: AtomicBool::new(false),
            exit: watch::channel(Exit::Pending).0,
        }
    }

    pub(super) fn begin(&self) -> Result<()> {
        if self.reading.swap(true, Ordering::Relaxed) {
            return Err(Error::from_reason(
                "Direct terminal already has an observer",
            ));
        }
        Ok(())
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

    pub(super) async fn confirm(&self) -> Result<()> {
        let mut exit = self.exit.subscribe();
        if exit
            .wait_for(|status| *status != Exit::Pending)
            .await
            .is_ok_and(|status| *status == Exit::Delivered)
        {
            return Ok(());
        }
        Err(Error::from_reason(
            "Candidate cleanup required: original PTY exit was not confirmed",
        ))
    }

    pub(super) async fn publish(
        &self,
        exit: &DirectPtyExitCallback,
        event: OfficeDirectPtyExit,
    ) -> Result<()> {
        let (reply, result) = oneshot::channel();
        let publication = self.exit.clone();
        let status = exit.call_with_return_value(
            event,
            ThreadsafeFunctionCallMode::NonBlocking,
            move |outcome, _| {
                // Commit on the same Office turn that delivered the exit.
                publication.send_replace(if outcome.is_ok() {
                    Exit::Delivered
                } else {
                    Exit::Unconfirmed
                });
                let _ = reply.send(outcome);
                Ok(())
            },
        );
        if status != Status::Ok {
            self.unconfirmed();
            return Err(Error::new(
                status,
                "Direct terminal exit publication unavailable",
            ));
        }
        match result.await {
            Ok(outcome) => outcome,
            Err(_) => {
                self.unconfirmed();
                Err(Error::from_reason(
                    "Direct terminal exit publication did not settle",
                ))
            }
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
        assert!(original.begin().is_ok());
        assert!(original.begin().is_err());
        replacement.acknowledge();
        assert!(
            tokio::time::timeout(Duration::from_millis(1), original.confirm())
                .await
                .is_err()
        );
        original.acknowledge();
        assert!(original.delivered());
        assert!(original.confirm().await.is_ok());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_failed_exit_callback_never_confirms_the_stop() {
        let observation = Observation::new();
        observation.unconfirmed();
        observation.acknowledge();
        assert!(!observation.delivered());
        assert!(observation.confirm().await.is_err());
    }
}
