//! Resume the native submit flow with effects from the original paired terminal.
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_pane_activity::{
    screen_regex::ScreenRegex,
    submit_flow::{
        Effect, Finish, Input, SubmitFlow, TurnSignals, WriteGate, pastes_instead_of_keys,
    },
};

#[napi(object, object_to_js = false)]
pub struct OfficeSubmitFlowOptions {
    pub text: Utf16String,
    pub glyph: Option<String>,
    pub working_line: Option<String>,
    pub require_empty: bool,
    pub still_idle: bool,
    pub gated: bool,
    pub from_empty: Option<bool>,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeSubmitAction {
    Capture,
    Watch,
    CheckGate,
    TypeText,
    Sleep,
    PressEnter,
    Done,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSubmitFlowFinish {
    pub outcome: &'static str,
    pub typed_unsent: bool,
    pub typed_seen: bool,
}

impl From<Finish> for OfficeSubmitFlowFinish {
    fn from(finish: Finish) -> Self {
        Self {
            outcome: finish.outcome.code(),
            typed_unsent: finish.typed_unsent,
            typed_seen: finish.typed_seen,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeSubmitEffect {
    pub action: OfficeSubmitAction,
    pub delay_ms: u32,
    pub finish: Option<OfficeSubmitFlowFinish>,
    pub logs: Vec<String>,
}

#[napi]
pub struct OfficeSubmitFlow(SubmitFlow);

#[napi]
impl OfficeSubmitFlow {
    #[napi(constructor)]
    pub fn new(options: OfficeSubmitFlowOptions) -> Result<Self> {
        let working_line = options
            .working_line
            .filter(|line| !line.is_empty())
            .as_deref()
            .map(ScreenRegex::shipped)
            .transpose()
            .map_err(|error| {
                Error::from_reason(format!("capabilities.workDetect.workingLine {error}"))
            })?;
        let signals = TurnSignals {
            glyph: options.glyph,
            working_line,
        };
        let gate = WriteGate {
            still_idle: options.still_idle,
            gated: options.gated,
        };
        Ok(Self(SubmitFlow::new(
            &options.text,
            signals,
            options.require_empty,
            gate,
            options.from_empty,
        )))
    }

    #[napi]
    pub fn start(&mut self) -> Result<OfficeSubmitEffect> {
        self.resume(Input::Begin)
    }

    #[napi]
    pub fn screen(&mut self, screen: Option<Utf16String>) -> Result<OfficeSubmitEffect> {
        self.resume(Input::Screen(screen.as_deref()))
    }

    #[napi]
    pub fn gate(&mut self, open: bool) -> Result<OfficeSubmitEffect> {
        self.resume(Input::Gate(open))
    }

    #[napi]
    pub fn typed(&mut self, typed: bool) -> Result<OfficeSubmitEffect> {
        self.resume(Input::Typed(typed))
    }

    #[napi]
    pub fn slept(&mut self) -> Result<OfficeSubmitEffect> {
        self.resume(Input::Slept)
    }

    #[napi]
    pub fn enter_sent(&mut self) -> Result<OfficeSubmitEffect> {
        self.resume(Input::EnterSent)
    }

    fn resume(&mut self, input: Input<'_>) -> Result<OfficeSubmitEffect> {
        let effect = self
            .0
            .resume(input)
            .map_err(|_| Error::from_reason("Terminal submit resumed with an unexpected effect"))?;
        let (action, delay_ms, finish) = match effect {
            Effect::Capture => (OfficeSubmitAction::Capture, 0, None),
            Effect::Watch => (OfficeSubmitAction::Watch, 0, None),
            Effect::CheckGate => (OfficeSubmitAction::CheckGate, 0, None),
            Effect::TypeText => (OfficeSubmitAction::TypeText, 0, None),
            Effect::Sleep(delay) => (OfficeSubmitAction::Sleep, delay as u32, None),
            Effect::PressEnter => (OfficeSubmitAction::PressEnter, 0, None),
            Effect::Done(finish) => (OfficeSubmitAction::Done, 0, Some(finish.into())),
        };
        Ok(OfficeSubmitEffect {
            action,
            delay_ms,
            finish,
            logs: self.0.take_logs(),
        })
    }
}

#[napi]
pub fn office_pastes_instead_of_keys(text: Utf16String, limit: Option<u32>) -> bool {
    pastes_instead_of_keys(limit.map(|limit| limit as usize), &text)
}
