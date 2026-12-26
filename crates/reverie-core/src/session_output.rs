//! Bounded UTF-16 output staging for the session's two parser paths.

mod interactive;
mod prompt;

pub use interactive::{InteractiveBatch, InteractiveOutput};
pub use prompt::{PromptBatch, PromptOutput};

const MAX_OUTPUT_UNITS: usize = 64 * 1024;

pub struct OutputDeadline {
    pub id: u32,
    pub delay_ms: u64,
}

#[derive(Default)]
struct PendingFlush {
    issued: u32,
    current: Option<u32>,
}

impl PendingFlush {
    fn arm(&mut self, delay_ms: u64) -> Option<OutputDeadline> {
        if self.current.is_some() {
            return None;
        }
        let id = self.issued.checked_add(1)?;
        self.issued = id;
        self.current = Some(id);
        Some(OutputDeadline { id, delay_ms })
    }

    fn take(&mut self, id: u32) -> bool {
        if self.current != Some(id) {
            return false;
        }
        self.cancel();
        true
    }

    fn cancel(&mut self) {
        self.current = None;
    }
}
