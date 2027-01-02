//! Pane observations and original probe completions on the private session lanes.
use super::{Number, RequestId, session_dialogs::Scheduled};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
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
    Snapshot,
    NoteWorking,
    NoteIdle,
    ClearWatching,
    BeginProbe {
        now: Number,
    },
    ShareProbe {
        id: u32,
    },
    JoinProbe,
    CompleteProbe {
        id: u32,
        working: Option<bool>,
        watching: Option<Vec<u16>>,
    },
    CancelProbe {
        id: u32,
    },
    ResolveProbe {
        id: u32,
        current: bool,
        working: Option<bool>,
    },
    RejectProbe {
        id: u32,
    },
    ReleaseProbeResult {
        id: u32,
    },
    ComposerSeen,
    Elapsed {
        id: u32,
        last_activity_at: Number,
        now: Number,
    },
    Observed(Observation),
    DiscardReads,
    FeedSubmitted {
        input: Vec<u16>,
        gap: bool,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Observation {
    pub id: u32,
    pub current: bool,
    pub working: Option<bool>,
    pub last_activity_at: Number,
    pub now: Number,
    pub starting: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum IdleAction {
    Read,
    Recheck,
    Working,
    AnnounceIdle,
    AlreadyIdle,
}
impl IdleAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Recheck => "recheck",
            Self::Working => "working",
            Self::AnnounceIdle => "announce-idle",
            Self::AlreadyIdle => "already-idle",
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IdleStep {
    pub action: IdleAction,
    pub next: Option<Scheduled>,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Reply {
    Snapshot {
        working: bool,
        watching: Option<String>,
        probe_working: Option<bool>,
        probe_in_flight: bool,
    },
    Changed {
        value: Option<bool>,
    },
    Probe {
        id: Option<u32>,
    },
    Shared {
        id: Option<u32>,
    },
    Settled {
        value: bool,
    },
    Deadline {
        next: Option<Scheduled>,
    },
    Step {
        step: Option<IdleStep>,
    },
    Submitted {
        prompts: Vec<Vec<u16>>,
    },
    Done,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ProbeResult {
    Unknown,
    Observed { working: Option<bool> },
    Rejected,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ProbePoll {
    Pending,
    Complete { result: ProbeResult },
}
