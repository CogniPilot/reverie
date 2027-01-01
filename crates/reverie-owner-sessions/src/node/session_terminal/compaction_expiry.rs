use crate::node::deadline::{Deadline, DeadlineListener};
use napi_derive::napi;
use reverie_application::office_sessions::terminal_timing::CompactionTimeout;

#[napi]
pub struct OfficeCompactionExpiry(pub(super) CompactionTimeout);

#[napi]
impl OfficeCompactionExpiry {
    #[napi]
    pub fn listen(&mut self, on_elapsed: DeadlineListener) {
        if let Some(deadline) = self.0.take_deadline() {
            Deadline::from_core(deadline).listen(on_elapsed);
        }
    }
}
