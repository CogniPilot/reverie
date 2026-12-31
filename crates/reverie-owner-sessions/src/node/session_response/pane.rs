//! Direct listeners snapshot the original native blocks before scheduling
//! parsing. The paired listener reads those blocks in the front instead.
use crate::node::terminal_buffer::OfficeTerminalBuffer;
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::pane_response::{self, Source};
use reverie_contracts::js_json::{self, Value};
use reverie_core::terminal_buffer::TerminalBuffer;

#[napi(string_enum = "lowercase")]
pub enum OfficeResponseSource {
    Claude,
    Codex,
    DeepSeek,
    Pane,
}

#[napi]
pub fn office_response_source(
    mode: String,
    local: bool,
    transcript: Option<String>,
) -> OfficeResponseSource {
    match pane_response::source(&mode, local, transcript.as_deref()) {
        Source::Claude => OfficeResponseSource::Claude,
        Source::Codex => OfficeResponseSource::Codex,
        Source::DeepSeek => OfficeResponseSource::DeepSeek,
        Source::Pane => OfficeResponseSource::Pane,
    }
}

enum Snapshot {
    Blocks(TerminalBuffer),
    Units(Utf16String),
}

#[napi]
pub fn office_read_pane_response(
    full: bool,
    text: Option<Utf16String>,
    recording: Option<&OfficeTerminalBuffer>,
) -> Result<AsyncTask<ReadPaneResponse>> {
    let snapshot = match (text, recording) {
        (None, Some(buffer)) => Snapshot::Blocks(buffer.recording()),
        (Some(text), None) => Snapshot::Units(text),
        _ => return Err(Error::from_reason("Expected one terminal recording")),
    };
    Ok(AsyncTask::new(ReadPaneResponse { snapshot, full }))
}

pub struct ReadPaneResponse {
    snapshot: Snapshot,
    full: bool,
}

impl Task for ReadPaneResponse {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        let row = match &self.snapshot {
            Snapshot::Blocks(buffer) => pane_response::from_recording(Some(buffer), self.full),
            Snapshot::Units(units) => pane_response::from_units(units.to_vec(), self.full),
        };
        let mut wire = String::new();
        js_json::stringify(&Value::Object(row), &mut wire);
        Ok(wire)
    }

    fn resolve(&mut self, _env: Env, wire: String) -> Result<String> {
        Ok(wire)
    }
}
