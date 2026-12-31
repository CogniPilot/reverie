//! The console passes admitted session observations to the native Codex reader.
use napi::{Env, Error, Result, Task};
use reverie_application::office_sessions::transcripts::codex_selection::{
    CodexRollouts, PaneObservation,
};
use reverie_contracts::js_json;
use reverie_core::live_sessions::{ConversationPin, ResponseObservation, SessionRead};
use std::{path::PathBuf, sync::Arc};

impl ReadCodexRollout {
    pub(in crate::node) fn select(
        selector: Arc<CodexRollouts>,
        pin: ConversationPin,
        original: (&SessionRead, &ResponseObservation),
        home: String,
        sibling_submits: Vec<f64>,
        full: bool,
    ) -> Result<Self> {
        let (read, observed) = original;
        let invalid = || Error::from_reason("Invalid transcript session selection");
        let working_dir = observed.working_dir.as_deref().ok_or_else(invalid)?;
        Ok(Self {
            selector,
            home: PathBuf::from(home),
            pane: PaneObservation {
                pin,
                session: String::from_utf16(read.id()).map_err(|_| invalid())?,
                working_dir: String::from_utf16(working_dir).map_err(|_| invalid())?,
                last_submit_at: observed.submitted.unwrap_or(0.0),
                resume_id: observed
                    .resume_id
                    .as_deref()
                    .map(String::from_utf16)
                    .transpose()
                    .map_err(|_| invalid())?,
                sibling_submits,
            },
            full,
        })
    }
}

pub struct ReadCodexRollout {
    selector: Arc<CodexRollouts>,
    home: PathBuf,
    pane: PaneObservation,
    full: bool,
}

impl Task for ReadCodexRollout {
    type Output = Option<String>;
    type JsValue = Option<String>;

    fn compute(&mut self) -> Result<Self::Output> {
        Ok(self
            .selector
            .response(&self.home, &self.pane, self.full)
            .map(|response| {
                let mut wire = String::new();
                js_json::stringify(&response, &mut wire);
                wire
            }))
    }

    fn resolve(&mut self, _env: Env, wire: Self::Output) -> Result<Self::JsValue> {
        Ok(wire)
    }
}
