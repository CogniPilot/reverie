//! The console passes admitted session observations to the native Codex reader.
use napi::{Env, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::codex_selection::{
    CodexRollouts, PaneObservation,
};
use reverie_contracts::js_json;
use std::{path::PathBuf, sync::Arc};

#[napi]
#[derive(Default)]
pub struct OfficeCodexRollouts(Arc<CodexRollouts>);

#[napi(object, object_to_js = false)]
pub struct OfficeCodexPane {
    pub id: String,
    pub working_dir: String,
    pub last_submit_at: f64,
    pub resume_id: Option<String>,
    pub sibling_submits: Vec<f64>,
}

#[napi]
impl OfficeCodexRollouts {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn response(
        &self,
        home: String,
        pane: OfficeCodexPane,
        full: bool,
    ) -> AsyncTask<ReadCodexRollout> {
        AsyncTask::new(ReadCodexRollout {
            selector: self.0.clone(),
            home: PathBuf::from(home),
            pane: PaneObservation {
                session: pane.id,
                working_dir: pane.working_dir,
                last_submit_at: pane.last_submit_at,
                resume_id: pane.resume_id,
                sibling_submits: pane.sibling_submits,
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
