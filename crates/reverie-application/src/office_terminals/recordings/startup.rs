use super::{Recording, Recordings, Registry};
use reverie_contracts::terminal_lane_v1::{RecordingReply, Refusal, RequestId};
use std::sync::PoisonError;

impl Registry {
    pub(super) fn arm_claude_startup(&mut self, id: RequestId) -> Result<RecordingReply, Refusal> {
        let attempt = self.next_id()?;
        self.recording(id)?.startup.arm(attempt);
        Ok(RecordingReply::ClaudeStartupArmed { attempt })
    }
}

impl Recording {
    fn poll_startup(&mut self, attempt: RequestId) -> Result<Option<bool>, Refusal> {
        let buffer = self.pending.is_none().then_some(&mut self.buffer);
        let ready = self.startup.poll(&attempt, buffer)?;
        if ready == Some(true) {
            self.changed();
            self.notify(&[]);
        }
        Ok(ready)
    }
}

impl Recordings {
    pub(in crate::office_terminals) async fn await_claude_startup(
        &self,
        recording: RequestId,
        attempt: RequestId,
    ) -> Result<bool, Refusal> {
        let watch = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recording(recording)?
            .startup
            .claim(&attempt)?;
        watch
            .wait(
                || {
                    self.0
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .recording(recording)?
                        .poll_startup(attempt)
                },
                || {
                    let mut registry = self.0.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Ok(recording) = registry.recording(recording) {
                        recording.startup.cancel(&attempt);
                    }
                },
            )
            .await
    }
}
