//! Car mode on the owner's page reports a message addressed to the owner that it did not play, or cut
//! short. The agent that wrote it gets one private line saying what the app did, once per message, in
//! its hook queue. Only the owner's page plays aloud: an agent saying what the owner heard would be a
//! note in the owner's name.
use super::{
    NOT_FOUND, Problem, Reply, UNAVAILABLE, WritingAuthority, read_json_body, serialize_success,
};
use hyper::{Request, body::Incoming};
use reverie_application::office_sessions::observe_seat;
use reverie_store::chat_database::office_rooms::{
    LiveChat, Playback, PlaybackOutcome, PlaybackReason,
};
use reverie_store::owner_account::office_identity::roster;
use serde::{Deserialize, Serialize};

pub(super) const UNCONFIRMED: Problem =
    Problem::new(503, "The playback report is unconfirmed. Send it again");
const CHANGED: Problem = Problem::new(
    409,
    "The session or room changed. Check the Office before trying again",
);
const INVALID: Problem = Problem::new(400, "Send the playback outcome and its reason");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    outcome: String,
    reason: String,
}

/// What car mode did with the message, and why.
pub(super) struct Report {
    outcome: PlaybackOutcome,
    reason: PlaybackReason,
}

pub(super) async fn read_report(request: Request<Incoming>) -> Result<Report, Problem> {
    let body = read_json_body(request, 256).await?;
    parse_report(&body).ok_or(INVALID)
}

fn parse_report(body: &[u8]) -> Option<Report> {
    let draft: Draft = serde_json::from_slice(body).ok()?;
    Some(Report {
        outcome: PlaybackOutcome::parse(&draft.outcome)?,
        reason: PlaybackReason::parse(&draft.reason)?,
    })
}

impl WritingAuthority<'_> {
    pub(super) fn playback(
        &self,
        writer: &mut LiveChat,
        message: &str,
        report: &Report,
    ) -> Result<Reply, Problem> {
        let root = writer.root().to_path_buf();
        if !roster::can_access_room(&root, &self.browser.scope, self.target)
            .map_err(|_| UNAVAILABLE)?
        {
            return Err(NOT_FOUND);
        }
        let facts = match writer
            .playback_facts(self.target, message)
            .map_err(|_| UNAVAILABLE)?
        {
            Playback::Missing => return Err(NOT_FOUND),
            Playback::NoMessage => return Err(Problem::new(404, "No such message")),
            Playback::Quiet => return told(false),
            Playback::Author(facts) => facts,
        };
        // An author whose pane takes no typed chat (it polls, or runs a shell) and one that is not open
        // are told nothing, and the message is not marked as told.
        let listens = observe_seat(&root, &facts.author)
            .map_err(|_| UNAVAILABLE)?
            .is_some_and(|seat| seat.accepts_chat());
        if !listens {
            return told(false);
        }
        if self.admit(&root).is_none() {
            return Err(CHANGED);
        }
        let at = super::now_ms() as f64;
        told(
            facts
                .tell(&root, report.outcome, report.reason, at)
                .map_err(|_| UNAVAILABLE)?,
        )
    }
}

fn told(told: bool) -> Result<Reply, Problem> {
    #[derive(Serialize)]
    struct Told {
        told: bool,
    }
    serialize_success(Told { told })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_names_one_known_outcome_and_reason_and_nothing_else() {
        let report = parse_report(br#"{"outcome":"not-played","reason":"other-room"}"#).unwrap();
        assert_eq!(report.outcome, PlaybackOutcome::NotPlayed);
        assert_eq!(report.reason, PlaybackReason::OtherRoom);
        for body in [
            r#"{"outcome":"played","reason":"other-room"}"#,
            r#"{"outcome":"interrupted","reason":"bored"}"#,
            r#"{"outcome":"interrupted"}"#,
            r#"{"outcome":"interrupted","reason":"stopped","sessionId":"other"}"#,
            "[]",
        ] {
            assert!(parse_report(body.as_bytes()).is_none(), "{body}");
        }
    }
}
