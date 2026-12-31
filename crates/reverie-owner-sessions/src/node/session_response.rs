//! Asynchronous transport for a transcript selected by the Office session route.
use napi::{Env, Error, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::claude_response::{self, Context};
use reverie_contracts::js_json;
use std::path::PathBuf;

pub mod claude_history;
pub mod codex;
pub mod codex_history;
pub mod delivery;
pub mod omp;
pub mod pane;
pub mod resume;
pub mod selection;

#[napi(string_enum = "kebab-case")]
pub enum OfficeClaudeResponseContext {
    Latest,
    Turn,
    Full,
}

#[napi]
pub fn office_read_claude_response(
    path: String,
    context: OfficeClaudeResponseContext,
) -> AsyncTask<ReadResponse> {
    let context = match context {
        OfficeClaudeResponseContext::Latest => Context::Latest,
        OfficeClaudeResponseContext::Turn => Context::Turn,
        OfficeClaudeResponseContext::Full => Context::Full,
    };
    AsyncTask::new(ReadResponse(PathBuf::from(path), context))
}

pub struct ReadResponse(PathBuf, Context);

impl Task for ReadResponse {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        let projection = claude_response::read(&self.0, self.1)
            .map_err(|error| Error::from_reason(error.to_string()))?;
        let mut wire = String::new();
        js_json::stringify(&projection, &mut wire);
        Ok(wire)
    }

    fn resolve(&mut self, _env: Env, wire: String) -> Result<String> {
        Ok(wire)
    }
}
