use crate::node::deadline::Deadline;
use napi_derive::napi;
use reverie_core::session_terminal::{LaunchSettle, LaunchSettleOutcome};
use std::time::Duration;
use tokio::sync::watch;

#[napi]
pub struct OfficeLaunchSettle {
    pub(super) attempt: LaunchSettle,
    deadline: Deadline,
    clear_deadline: Option<Deadline>,
}

impl OfficeLaunchSettle {
    pub(super) fn new(attempt: LaunchSettle) -> (watch::Sender<()>, Self) {
        let (cancel, deadline) =
            Deadline::start(Duration::from_millis(u64::from(attempt.delay_ms())));
        let clear_deadline = attempt.clear_delay_ms().and_then(|clear| {
            let offset = attempt.delay_ms().checked_sub(clear)?;
            deadline.earlier_by(Duration::from_millis(u64::from(offset)))
        });
        (
            cancel,
            Self {
                attempt,
                deadline,
                clear_deadline,
            },
        )
    }
}

#[napi]
impl OfficeLaunchSettle {
    #[napi]
    pub async fn wait(&self) -> bool {
        self.deadline.wait().await
    }

    #[napi]
    pub async fn wait_for_shell_clear(&self) -> bool {
        match &self.clear_deadline {
            Some(deadline) => deadline.wait().await,
            None => false,
        }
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
