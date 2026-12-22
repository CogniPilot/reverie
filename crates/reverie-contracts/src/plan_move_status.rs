//! Owner-facing routes and command input for the active plan move journal.
mod account;
mod force;
mod intent;
mod requester;
mod seed;

pub use account::AccountSelection;
pub use force::ForceRequest;
pub use intent::{MoveIntent, PreparedSource};
pub use requester::RequesterEvidence;
pub use seed::valid_seed_scope;
use serde::{Deserialize, Serialize};

pub const PREFIX: &str = "/api/plans/moves/";
pub const RECENT: &str = "/api/plans/moves/recent";
pub const PREVIEW: &str = "/api/plans/moves/preview";
pub const SUFFIX: &str = "/status";
pub const ABANDON_SUFFIX: &str = "/abandon";
pub const ABANDON_RESPONSE_SECONDS: u64 = 75;
pub const PREVIEW_RESPONSE_SECONDS: u64 = 45;

pub fn valid_id(id: &str) -> bool {
    (1..=100).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AbandonInput {
    pub employee_id: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PreviewInput {
    pub employee_id: String,
    pub session_id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "destination"
    )]
    pub to_account: Option<String>,
}

fn destination<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
}

#[derive(Serialize)]
pub struct PreviewDestination {
    pub account: String,
    pub mode: &'static str,
}

pub fn abandon_id(path: &str) -> Option<&str> {
    let id = path.strip_prefix(PREFIX)?.strip_suffix(ABANDON_SUFFIX)?;
    (!id.contains('/')).then_some(id)
}
