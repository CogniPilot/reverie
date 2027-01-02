//! Transcript and cache operations on the retained session. The graph supplies the terminal.
use super::{Number, Thread};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResumeSource {
    Configured,
    RuntimeSelected,
    LegacyChain,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MuxResume {
    pub restored: bool,
    pub respawned: bool,
    pub actual_resume: Option<Vec<u16>>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Interactive {
    pub explicit_resume: Option<Vec<u16>>,
    pub omp_resume: Option<Vec<u16>>,
    pub codex_resume: Option<Vec<u16>>,
    pub configured_resume: Option<Vec<u16>>,
    pub mux: Option<MuxResume>,
    pub resume_source: ResumeSource,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ConversationRequest {
    BeginSelection,
    CancelSelection,
    UseLaunchAlias {
        id: Vec<u16>,
    },
    CompleteInteractiveLaunch {
        launch: Interactive,
    },
    LaunchCandidates {
        explicit_resume: Option<Vec<u16>>,
    },
    Observe {
        id: Vec<u16>,
        first_hand: bool,
    },
    ObserveRecovery {
        id: Vec<u16>,
        previous: Option<Vec<u16>>,
    },
    ProviderHook {
        event: String,
        id: Option<Vec<u16>>,
        now: Number,
        monotonic: Number,
    },
    RuntimeThreads,
    RestorePromptCache {
        json: String,
    },
    ReportPromptCache {
        json: String,
        now: Number,
    },
    PromptCache,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ConversationReply {
    Change {
        id_changed: bool,
        tail_changed: bool,
        record_changed: bool,
    },
    Hook {
        id_changed: bool,
        record_changed: bool,
        record_summary: bool,
    },
    Candidates {
        value: Vec<Vec<u16>>,
    },
    Threads {
        value: Vec<Thread>,
    },
    PromptCache {
        value: Option<String>,
    },
    Reported {
        value: bool,
    },
    Done,
}
