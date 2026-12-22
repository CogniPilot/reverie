//! The turn summary a boxed worker's own hooks read at `GET /api/chatrooms/turn-summary?fresh=1`. It
//! carries the Reverie notices waiting for the worker and consumes exactly what it carried. The summary
//! of pending messages has not moved from the console, so a request for the whole summary is refused
//! rather than answered as if nothing were pending.
use super::{Observation, headers, json_reply, unavailable};
use crate::owner_identity::now_ms;
use reverie_core::office_access::employee::Caller;
use reverie_store::chat_database::office_rooms::agent_hook_summary;
use serde_json::{Value, json};
use std::path::Path;

const TAIL: &str = "/turn-summary";

pub(in crate::office_http) enum Request {
    /// A hook asks for what is new: `fresh=1`.
    Fresh,
    /// The whole pending summary, which the standalone Office does not assemble yet.
    Whole,
    Invalid,
}

impl Request {
    pub(super) fn at(path: &str, raw: Option<&str>) -> Option<Self> {
        if path != TAIL {
            return None;
        }
        if raw.is_some_and(|query| query.len() > 64) {
            return Some(Self::Invalid);
        }
        let Some(mut query) = headers::form_arguments(raw) else {
            return Some(Self::Invalid);
        };
        let fresh = query.remove("fresh");
        Some(match (fresh, query.is_empty()) {
            (None, true) => Self::Whole,
            (Some(Value::String(flag)), true) if flag == "1" => Self::Fresh,
            _ => Self::Invalid,
        })
    }

    pub(super) fn read(self, root: &Path, caller: Caller) -> Observation {
        let refused = |status, error: &str| {
            Observation::Reply(json_reply(status, &json!({"success":false,"error":error})))
        };
        match self {
            Self::Invalid => refused(400, "Summary accepts only fresh=1"),
            Self::Whole => refused(
                501,
                "This Office serves the turn summary only to hooks (fresh=1)",
            ),
            Self::Fresh => agent_hook_summary(root, caller, now_ms()).map_or_else(
                |_| Observation::Reply(unavailable()),
                |summary| Observation::Summary(Box::new(summary)),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_hook_form_of_the_summary_is_served() {
        let at = |query| Request::at(TAIL, query).unwrap();
        assert!(matches!(at(Some("fresh=1")), Request::Fresh));
        assert!(matches!(at(None), Request::Whole));
        assert!(matches!(at(Some("")), Request::Whole));
        for query in [
            "fresh=0",
            "fresh=1&fresh=1",
            "fresh=1&sessionId=other",
            "since=all",
        ] {
            assert!(matches!(at(Some(query)), Request::Invalid), "{query}");
        }
        assert!(Request::at("/turn-summaries", None).is_none());
        assert!(Request::at("/room-1/turn-summary", None).is_none());
    }
}
