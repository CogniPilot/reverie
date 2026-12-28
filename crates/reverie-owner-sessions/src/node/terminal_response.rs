//! Node transport for terminal history responses.
use super::terminal_buffer::OfficeTerminalBuffer;
use napi::bindgen_prelude::{AsyncTask, Either, Null, Utf16String};
use napi::{Env, Result, Task};
use napi_derive::napi;
use reverie_core::terminal_buffer::TerminalBuffer;
use reverie_core::terminal_response::{
    ControlPolicy, ReplayCapture, ReplayInput, ReplayRequest, ReplayResponse, ReplayText,
};

#[napi(object)]
pub struct OfficeReplayQuery {
    pub full: Option<String>,
    pub lines: Option<String>,
    pub tail: Option<Utf16String>,
    pub alt: Option<String>,
}

#[napi(object)]
pub struct OfficeReplayFrame {
    pub text: Utf16String,
    pub cols: Option<u32>,
    pub rows: Option<u32>,
    pub history_lines: Option<u32>,
}

#[napi(object)]
pub struct OfficeReplayInput {
    pub recording: Option<Utf16String>,
    pub capture: Option<OfficeReplayFrame>,
    pub remote: bool,
    pub uses_mux: bool,
    pub alternate_screen: Option<String>,
    pub collapse_redraws: bool,
}

#[napi(object)]
pub struct OfficeReplayResponse {
    pub terminal_buffer: Utf16String,
    pub source: String,
    pub full_size: f64,
    pub retained_bytes: f64,
    pub truncated: bool,
    pub truncation_reason: Either<String, Null>,
    pub history_lines_cut: bool,
    pub capture_cols: Option<u32>,
    pub capture_rows: Option<u32>,
    pub pane_history_lines: Option<u32>,
}

impl From<ReplayResponse> for OfficeReplayResponse {
    fn from(response: ReplayResponse) -> Self {
        Self {
            retained_bytes: response.buffer.len() as f64,
            terminal_buffer: response.buffer.into(),
            source: response.source.as_str().to_owned(),
            full_size: response.full_size as f64,
            truncated: response.truncation.is_some(),
            truncation_reason: response.truncation.map_or(Either::B(Null), |reason| {
                Either::A(reason.as_str().to_owned())
            }),
            history_lines_cut: response.history_lines_cut,
            capture_cols: response.capture_size.map(|(cols, _)| cols),
            capture_rows: response.capture_size.map(|(_, rows)| rows),
            pane_history_lines: response.pane_history_lines,
        }
    }
}

#[napi]
pub struct OfficeTerminalReplay {
    request: ReplayRequest,
}

#[napi]
impl OfficeTerminalReplay {
    #[napi(constructor)]
    pub fn new(query: OfficeReplayQuery, history_limit: u32, max_units: u32) -> Self {
        Self {
            request: ReplayRequest::new(
                query.full.as_deref(),
                query.lines.as_deref(),
                query.tail.as_deref(),
                query.alt.as_deref(),
                history_limit,
                max_units as usize,
            ),
        }
    }

    #[napi(getter)]
    pub fn history_lines(&self) -> Option<u32> {
        self.request.history_lines()
    }

    #[napi]
    pub fn switch_to_recording(&mut self, alternate_on: bool, remote_history: bool) -> bool {
        self.request
            .switch_to_recording(alternate_on, remote_history)
    }

    #[napi]
    pub fn compose(
        &self,
        input: OfficeReplayInput,
        recording: Option<&OfficeTerminalBuffer>,
    ) -> AsyncTask<ComposeReplay> {
        let has_capture = input
            .capture
            .as_ref()
            .is_some_and(|frame| !frame.text.is_empty());
        let buffer = recording
            .filter(|_| self.uses_recording(has_capture))
            .map(OfficeTerminalBuffer::recording);
        AsyncTask::new(ComposeReplay {
            request: self.request,
            input,
            buffer,
        })
    }

    #[napi]
    pub fn uses_recording(&self, pane_has_output: bool) -> bool {
        self.request.uses_recording(pane_has_output)
    }
}

pub struct ComposeReplay {
    request: ReplayRequest,
    input: OfficeReplayInput,
    buffer: Option<TerminalBuffer>,
}

impl Task for ComposeReplay {
    type Output = ReplayResponse;
    type JsValue = OfficeReplayResponse;

    fn compute(&mut self) -> Result<Self::Output> {
        let input = &self.input;
        let capture = input.capture.as_ref().map(|frame| ReplayCapture {
            text: ReplayText::Units(&frame.text),
            size: frame.cols.zip(frame.rows),
            history_lines: frame.history_lines,
        });
        let snapshot = self.buffer.take();
        Ok(self.request.compose(ReplayInput {
            capture,
            recording: snapshot.as_ref().map_or_else(
                || ReplayText::Units(input.recording.as_deref().unwrap_or_default()),
                ReplayText::Blocks,
            ),
            remote: input.remote,
            controls: ControlPolicy::for_cli(input.alternate_screen.as_deref(), input.uses_mux),
            collapse_redraws: input.collapse_redraws,
        }))
    }

    fn resolve(&mut self, _env: Env, response: Self::Output) -> Result<Self::JsValue> {
        Ok(response.into())
    }
}
