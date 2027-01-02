//! Dialog observations share the complete-document transport with run summaries.
use super::RequestId;
use serde::{Deserialize, Serialize};

/// One bounded screen and an overflow sentinel; the domain owns admissibility.
pub const CAPTURE_UNITS: usize = reverie_core::terminal_composer::MAX_SCREEN_UNITS + 1;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub handle: RequestId,
    pub action: Action,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Action {
    Footer,
    ScheduleScan,
    ScheduleAfterInput,
    Poll {
        id: u32,
        working: bool,
    },
    BeginCapture,
    CompleteCapture {
        id: u32,
        screen: Option<Vec<u16>>,
        working: bool,
    },
    NoteWorking,
    DiscardCapture,
    Stop,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scheduled {
    pub id: u32,
    pub delay_ms: u64,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Poll {
    pub next: Option<Scheduled>,
    pub capture: Option<u32>,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Reply {
    Footer { units: Option<Vec<u16>> },
    Scheduled { next: Option<Scheduled> },
    Polled { poll: Option<Poll> },
    Capture { id: Option<u32> },
    Changed { value: bool },
    Done,
}
