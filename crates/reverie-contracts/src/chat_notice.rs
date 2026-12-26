//! Worker notice disposition wire contract.
use serde::{Deserialize, Serialize};

pub const RESOLVE_PATH: &str = "/api/v1/chatrooms/notices/resolve";
pub const RESOLVE_TAIL: &str = "/notices/resolve";
pub const HISTORY_TAIL: &str = "/notices/history";
pub const BEFORE_TAIL: &str = "/notices/pending-before";
pub const HISTORY_PATH: &str = "/api/v1/chatrooms/notices/history";
pub const BEFORE_PATH: &str = "/api/v1/chatrooms/notices/pending-before";
pub const STALE_MIN_AGE_MS: u64 = 72 * 60 * 60 * 1000;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Cursor {
    pub at: u64,
    pub id: String,
}

pub fn epoch_ms(raw: &str) -> Option<u64> {
    if !(1..=16).contains(&raw.len()) || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: u64 = raw.parse().ok()?;
    (value < (1u64 << 53)).then_some(value)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Disposition {
    Handled,
    Stale,
    Superseded,
}

impl Disposition {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Handled => "handled",
            Self::Stale => "stale",
            Self::Superseded => "superseded",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResolveRequest {
    pub room_id: String,
    pub message_id: String,
    pub read_token: String,
    pub disposition: Disposition,
    #[serde(
        default,
        deserialize_with = "replacement",
        skip_serializing_if = "Option::is_none"
    )]
    pub replacement: Option<ReadPointer>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReadPointer {
    pub room_id: String,
    pub message_id: String,
    pub read_token: String,
}

fn replacement<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ReadPointer>, D::Error> {
    ReadPointer::deserialize(deserializer).map(Some)
}
