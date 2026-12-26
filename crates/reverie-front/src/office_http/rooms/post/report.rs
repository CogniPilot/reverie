//! The primary owner reports an agent's message to the room's coordinator, in the owner's direct
//! conversation with the coordinator, so the other members, including the one reported, do not see it.
//! The report is in the chat audit log before it is sent.
use super::{
    NOT_FOUND, Problem, Reply, UNAVAILABLE, WritingAuthority, read_json_body, serialize_success,
};
use hyper::{Request, body::Incoming};
use reverie_contracts::pane_text::quote_javascript;
use reverie_core::chat_message::{trim, whitespace};
use reverie_store::chat_database::office_rooms::{
    DirectOpened, Draft, LiveChat, Post, ReportFacts, Reportable,
};
use reverie_store::owner_account::office_identity::{self, roster};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

pub(super) const UNCONFIRMED: Problem = Problem::new(
    503,
    "The report is unconfirmed. Check your direct messages before trying again",
);
const CHANGED: Problem = Problem::new(
    409,
    "The session or conversation changed. Check the Office before trying again",
);
/// The console's longest reason, in UTF-16 code units.
const MAX_REASON_UNITS: usize = 1000;
/// How much of the reported message the coordinator is shown, in UTF-16 code units.
const SNIPPET_UNITS: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportDraft {
    reason: Option<String>,
}

/// Why the message is being reported; it may be left out.
pub(super) async fn read_reason(request: Request<Incoming>) -> Result<String, Problem> {
    let body = read_json_body(request, 4 * MAX_REASON_UNITS + 64).await?;
    let draft: ReportDraft = serde_json::from_slice(&body)
        .map_err(|_| Problem::new(400, "Send an optional reason for the report"))?;
    let reason = draft.reason.unwrap_or_default();
    if reason.encode_utf16().count() > MAX_REASON_UNITS {
        return Err(Problem::new(
            400,
            "A report reason is at most 1000 characters",
        ));
    }
    Ok(reason)
}

impl WritingAuthority<'_> {
    pub(super) fn report(
        &self,
        writer: &mut LiveChat,
        message: &str,
        reason: &str,
    ) -> Result<Reply, Problem> {
        let root = writer.root().to_path_buf();
        if !roster::can_access_room(&root, &self.browser.scope, self.target)
            .map_err(|_| UNAVAILABLE)?
        {
            return Err(NOT_FOUND);
        }
        let facts = match writer
            .report_facts(self.target, message)
            .map_err(|_| UNAVAILABLE)?
        {
            Reportable::Facts(facts) => facts,
            Reportable::Missing => return Err(NOT_FOUND),
            Reportable::NoMessage => return Err(Problem::new(404, "No such message")),
            Reportable::Refused { code, error } => return Ok(super::edit::rejected(code, error)),
        };
        let zone = office_identity::primary_display_zone(&root).map_err(|_| UNAVAILABLE)?;
        let text = report_text(&facts, reason, &zone);
        let by = String::from_utf16_lossy(&self.author_name(writer)?);
        if self.admit(&root).is_none() {
            return Err(CHANGED);
        }
        let at = super::now_ms() as i64;
        writer
            .record_report(self.target, &by, reason, &facts, at)
            .map_err(|_| UNAVAILABLE)?;
        let dm = self.coordinator_direct(writer, &facts, at)?;
        let direct = WritingAuthority {
            target: &dm,
            ..*self
        };
        match direct.append(writer, Draft::note(text))? {
            Post::Saved(message) => reported(message, &dm),
            Post::Missing => Err(NOT_FOUND),
            Post::Held => Err(UNCONFIRMED),
            Post::Invalid(_) | Post::Refused => Err(CHANGED),
        }
    }

    /// The owner's direct conversation with the coordinator, opened if there is none yet.
    fn coordinator_direct(
        &self,
        writer: &mut LiveChat,
        facts: &ReportFacts,
        at: i64,
    ) -> Result<String, Problem> {
        let name = facts.coordinator_name.encode_utf16().collect::<Vec<_>>();
        let opened = writer
            .open_primary_direct(
                &facts.coordinator,
                &name,
                at,
                |root| {
                    let guard = self.sessions.blocking_lock();
                    self.browser_current(root, &guard).then_some(guard)
                },
                |root, guard| self.browser_current(root, guard),
            )
            .map_err(|_| UNAVAILABLE)?;
        match opened {
            DirectOpened::Existing(id) | DirectOpened::Created(id) => Ok(id),
            DirectOpened::Refused(_) | DirectOpened::Changed => Err(CHANGED),
            DirectOpened::Held => Err(UNCONFIRMED),
        }
    }
}

fn reported(message: Box<RawValue>, dm: &str) -> Result<Reply, Problem> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Reported<'a> {
        message: Box<RawValue>,
        dm_id: &'a str,
    }
    serialize_success(Reported { message, dm_id: dm })
}

/// The report as the console words it for the coordinator.
fn report_text(facts: &ReportFacts, reason: &str, zone: &str) -> Vec<u16> {
    let quote =
        |text: &str, max: f64| quote_javascript(&text.encode_utf16().collect::<Vec<_>>(), max);
    let when = reverie_time_zone::display_time(facts.at as i64, zone)
        .unwrap_or_else(|| "\u{2014}".to_owned());
    let mut text = format!(
        "REPORT from the user about a message in {} by {} ({when}): {}",
        quote(&facts.room_name, 80.),
        quote(&facts.author, 80.),
        quote_javascript(&snippet(&facts.text), SNIPPET_UNITS as f64),
    );
    let reason = reason.encode_utf16().collect::<Vec<_>>();
    let reason = trim(&reason);
    if !reason.is_empty() {
        text.push_str(" Reason: ");
        text.push_str(&quote_javascript(reason, MAX_REASON_UNITS as f64));
    }
    text.push_str(" Please look into it and tell the user what you find.");
    text.encode_utf16().collect()
}

/// The message on one line: each run of white space is one space, trimmed and cut to the snippet length.
fn snippet(text: &str) -> Vec<u16> {
    let mut collapsed = Vec::with_capacity(text.len());
    let mut in_space = false;
    for unit in text.encode_utf16() {
        if whitespace(unit) {
            if !in_space {
                collapsed.push(u16::from(b' '));
            }
            in_space = true;
        } else {
            collapsed.push(unit);
            in_space = false;
        }
    }
    let mut snippet = trim(&collapsed).to_vec();
    snippet.truncate(SNIPPET_UNITS);
    if snippet.is_empty() {
        "(attachment)".encode_utf16().collect()
    } else {
        snippet
    }
}
