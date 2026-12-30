//! Admission, observations and completions for paired terminal waits.
use super::{RecordingPart, RequestId};
use reverie_core::session_waits::{Capacity, Completion, Evidence, Kind, Outcome, Signal};
use serde::{Deserialize, Serialize};

/// Long-poll replies have their own capacity, independent of ordinary lane commands.
pub const MAX_WAIT_REPLIES: u16 = 512;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitLimits {
    pub total: u16,
    pub owner: u16,
    pub session: u16,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitRequest {
    pub session: RecordingPart,
    pub owner: Option<RecordingPart>,
    pub timeout_ms: u32,
    pub aborted: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitHistory {
    pub recording: RequestId,
    pub units: u32,
}

/// A paired HTTP signal wait admitted for this session and attached display.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachedSignalWait {
    pub registration: std::num::NonZeroU32,
    pub attachment: RequestId,
    pub recording: RequestId,
    pub wait: WaitRequest,
    pub until: Vec<Signal>,
    pub current: Option<Signal>,
    pub fresh: bool,
}

/// Authorization and observations at the moment the console reserves an HTTP wait.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HttpWaitGrant {
    pub registration: std::num::NonZeroU32,
    pub attachment: Option<RequestId>,
    pub recording: RequestId,
    pub wait: WaitRequest,
    pub intent: HttpWaitIntent,
    pub status: String,
    pub limit_paused: bool,
    pub hook_epoch: u64,
    pub pane_dead: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum HttpWaitIntent {
    Output {
        needle: RecordingPart,
        nocase: bool,
        history_units: u32,
    },
    Signal {
        until: Vec<Signal>,
        current: Option<Signal>,
        fresh: bool,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WaitRead {
    Configure {
        limits: WaitLimits,
    },
    Capacity {
        session: RecordingPart,
        owner: Option<RecordingPart>,
    },
    Counts {
        session: Option<RecordingPart>,
        owner: Option<RecordingPart>,
    },
    Signal {
        wait: WaitRequest,
        until: Vec<Signal>,
        current: Option<Signal>,
        fresh: bool,
    },
    Output {
        wait: WaitRequest,
        needle: RecordingPart,
        nocase: bool,
        history: Option<WaitHistory>,
    },
    NotifySignal {
        session: RecordingPart,
        signal: Signal,
    },
    NotifyOutput {
        session: RecordingPart,
        chunk: RecordingPart,
        offset: u32,
        total: u32,
    },
    CancelSession {
        session: RecordingPart,
        exit: bool,
    },
    Abort {
        token: u32,
    },
    EndPane {
        tokens: Vec<u32>,
        exited: bool,
    },
    Stop,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WaitScope {
    Total,
    Owner,
    Session,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WaitReply {
    Done,
    Count {
        settled: usize,
    },
    Counts {
        signal: usize,
        output: usize,
        owner: usize,
        total: usize,
        stopped: bool,
    },
    Limit {
        scope: WaitScope,
        max: usize,
    },
    Pending {
        token: u32,
    },
    Ready {
        result: WaitResult,
    },
}

impl From<Capacity> for WaitReply {
    fn from(value: Capacity) -> Self {
        let (scope, max) = match value {
            Capacity::Total(max) => (WaitScope::Total, max),
            Capacity::Owner(max) => (WaitScope::Owner, max),
            Capacity::Session(max) => (WaitScope::Session, max),
        };
        Self::Limit { scope, max }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WaitEvidence {
    Signal { signal: Option<Signal> },
    Output { snippet: Option<RecordingPart> },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitResult {
    pub timed_out: bool,
    pub immediate: bool,
    pub ended: bool,
    pub aborted: bool,
    pub waited_ms: u64,
    pub timeout_ms: u32,
    pub evidence: WaitEvidence,
}

impl TryFrom<Completion> for WaitResult {
    type Error = super::Refusal;

    fn try_from(value: Completion) -> Result<Self, Self::Error> {
        let timed_out = value.outcome == Outcome::TimedOut;
        let aborted = value.outcome == Outcome::Aborted;
        let ended = aborted || value.outcome == Outcome::Ended;
        let evidence = match (value.kind, value.outcome) {
            (Kind::Signal, Outcome::Observed(Evidence::Signal(signal))) => WaitEvidence::Signal {
                signal: Some(signal),
            },
            (Kind::Output, Outcome::Observed(Evidence::Output(text))) => WaitEvidence::Output {
                snippet: Some(RecordingPart::try_new(text).ok_or(super::Refusal::UNAVAILABLE)?),
            },
            (Kind::Signal, _) => WaitEvidence::Signal { signal: None },
            (Kind::Output, _) => WaitEvidence::Output { snippet: None },
        };
        Ok(Self {
            timed_out,
            immediate: value.immediate,
            ended,
            aborted,
            waited_ms: value.waited_ms,
            timeout_ms: value.timeout_ms,
            evidence,
        })
    }
}
