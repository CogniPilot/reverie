use crate::node::deadline::Deadline;
use napi_derive::napi;
use reverie_core::session_terminal::{LaunchSettle, LaunchSettleOutcome};
use std::time::Duration;
use tokio::sync::watch;

#[napi]
pub struct OfficeLaunchSettle {
    pub(super) attempt: LaunchSettle,
    deadline: Deadline,
}

impl OfficeLaunchSettle {
    pub(super) fn new(attempt: LaunchSettle) -> (watch::Sender<()>, Self) {
        let (cancel, deadline) =
            Deadline::start(Duration::from_millis(u64::from(attempt.delay_ms())));
        (cancel, Self { attempt, deadline })
    }
}

#[napi]
impl OfficeLaunchSettle {
    #[napi]
    pub async fn wait(&self) -> bool {
        self.deadline.wait().await
    }
}

#[napi(object)]
pub struct OfficeLaunchOutcome {
    pub announce_idle: bool,
    pub refresh: bool,
}

impl From<LaunchSettleOutcome> for OfficeLaunchOutcome {
    fn from(outcome: LaunchSettleOutcome) -> Self {
        Self {
            announce_idle: outcome.announce_idle,
            refresh: outcome.refresh,
        }
    }
}
