//! Private environment observations and original revocable captures.
use super::EnvironmentId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentEntry {
    pub key: Vec<u16>,
    pub value: Vec<u16>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum EnvironmentRead {
    Entries,
    Get {
        key: Vec<u16>,
    },
    Persisted {
        subscription: bool,
    },
    PendingRemovals,
    LaunchCurrent {
        token: EnvironmentId,
        recipe: Vec<u16>,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum EnvironmentRequest {
    Read {
        query: EnvironmentRead,
    },
    Update {
        remove: Vec<Vec<u16>>,
        assign: Vec<EnvironmentEntry>,
    },
    SelectAccount {
        assign: Vec<EnvironmentEntry>,
    },
    MergeLaunch {
        assign: Vec<EnvironmentEntry>,
        subscription: bool,
    },
    CaptureLaunch {
        recipe: Vec<u16>,
    },
    CaptureRemovals,
    AcknowledgeRemovals {
        token: EnvironmentId,
    },
    Release {
        token: EnvironmentId,
    },
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum EnvironmentReply {
    Entries {
        value: Option<Vec<EnvironmentEntry>>,
    },
    Value {
        value: Option<Vec<u16>>,
    },
    Keys {
        value: Option<Vec<Vec<u16>>>,
    },
    Launch {
        token: EnvironmentId,
    },
    Removals {
        token: EnvironmentId,
        keys: Option<Vec<Vec<u16>>>,
    },
    Current {
        value: bool,
    },
    Done,
}
