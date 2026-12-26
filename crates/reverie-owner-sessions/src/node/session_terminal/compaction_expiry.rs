use crate::node::deadline::{Deadline, DeadlineListener};
use napi_derive::napi;
use reverie_core::session_terminal::context::CompactionExpiry;
use std::time::Duration;
use tokio::sync::watch;

#[napi]
pub struct OfficeCompactionExpiry {
    pub(super) attempt: CompactionExpiry,
    deadline: Option<Deadline>,
}

impl OfficeCompactionExpiry {
    pub(super) fn new(attempt: CompactionExpiry, duration: Duration) -> (watch::Sender<()>, Self) {
        let (cancel, deadline) = Deadline::start(duration);
        (
            cancel,
            Self {
                attempt,
                deadline: Some(deadline),
            },
        )
    }
}

#[napi]
impl OfficeCompactionExpiry {
    #[napi]
    pub fn listen(&mut self, on_elapsed: DeadlineListener) {
        if let Some(deadline) = self.deadline.take() {
            deadline.listen(on_elapsed);
        }
    }
}
