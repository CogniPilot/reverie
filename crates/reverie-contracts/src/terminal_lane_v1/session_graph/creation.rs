use super::Number;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Creation {
    pub identity: Identity,
    pub runtime: Runtime,
    pub placement: Placement,
    pub tab: Tab,
    pub conversation: Conversation,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Identity {
    pub id: Vec<u16>,
    pub working_dir: Option<Vec<u16>>,
    pub remote: bool,
    pub docker_hooks: Option<bool>,
    pub worker_attach_only: bool,
    pub history_limit: Number,
    pub created_at: Number,
    pub parent_session_id: Option<Vec<u16>>,
    pub owner: Option<Vec<u16>>,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Priority {
    pub enabled: bool,
    pub nice_value: Number,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Runtime {
    pub mode: Vec<u16>,
    pub accepts_prompts: bool,
    pub resume_id: Option<Vec<u16>>,
    pub priority: Option<Priority>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Placement {
    pub use_mux: bool,
    pub docker: bool,
    pub remote: bool,
    pub worker_socket: Option<Vec<u16>>,
    pub resource_launch: bool,
    pub remote_viewer: bool,
    pub discovered: bool,
    pub docker_continuation: bool,
    pub restored_hold: bool,
    pub restored_unconfirmed_input: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Tab {
    pub name: Vec<u16>,
    pub source: Option<Vec<u16>>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Conversation {
    pub omp_resume: Option<Vec<u16>>,
    pub codex_resume: Option<Vec<u16>>,
    pub configured_resume: Option<Vec<u16>>,
    pub chain: Vec<Vec<u16>>,
    pub pending: bool,
    pub threads: Vec<Thread>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Thread {
    Id { key: Vec<u16>, thread: Vec<u16> },
    LegacyJson { key: Vec<u16>, json: Vec<u16> },
}
