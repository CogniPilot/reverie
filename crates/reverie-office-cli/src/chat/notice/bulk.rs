//! Bounded collection of a verified notice selection before any mutations.
use super::{
    Call, Disposition, Output, Request, directory_request, discovery, resolve, segment_allowed,
    wire,
};
use jiff::Timestamp;
use reverie_contracts::chat_notice::{BEFORE_PATH, Cursor, STALE_MIN_AGE_MS};
use serde::Deserialize;
use serde_json::json;
use serde_json::value::to_raw_value;
use std::collections::HashSet;

const PAGE_LIMIT: usize = 2000;
const MAX_PAGES: usize = 100;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Options {
    pub(super) room: Option<String>,
    pub(super) before: String,
    pub(super) now: i64,
    #[serde(default)]
    pub(super) stale: bool,
    #[serde(default)]
    pub(super) owner: bool,
    #[serde(default)]
    pub(super) dry_run: bool,
}

struct Selection {
    selector: String,
    before: Timestamp,
    humans: bool,
}

impl Options {
    fn selection(&self) -> Result<Selection, String> {
        let before = parse_time(self.before.trim())
            .filter(|before| (0..=self.now).contains(&before.as_millisecond()))
            .ok_or(
                "Use --before with a past time in epoch milliseconds or ISO 8601 with an offset",
            )?;
        let selector = self
            .room
            .clone()
            .filter(|name| !name.is_empty())
            .ok_or("--before needs an explicit --room")?;
        if self.owner && !self.stale {
            return Err("--owner requires --stale".to_owned());
        }
        if self.owner && self.now.saturating_sub(before.as_millisecond()) < STALE_MIN_AGE_MS as i64
        {
            return Err("--owner --stale needs a --before at least 72 hours ago".to_owned());
        }
        Ok(Selection {
            selector,
            before,
            humans: self.owner,
        })
    }
}

fn parse_time(raw: &str) -> Option<Timestamp> {
    if (1..=16).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_digit()) {
        return Timestamp::from_millisecond(raw.parse().ok()?).ok();
    }
    let time = raw.get(11..)?;
    if raw.as_bytes().get(10) != Some(&b'T')
        || !raw.get(..10).is_some_and(|date| {
            date.bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'-')
        })
        || !(time.ends_with('Z') || has_offset(time))
        || time.contains('[')
    {
        return None;
    }
    raw.parse().ok()
}

fn has_offset(time: &str) -> bool {
    time.as_bytes().last_chunk::<6>().is_some_and(|tail| {
        matches!(tail, [b'+' | b'-', hour_tens, hour_ones, b':', minute_tens, minute_ones]
            if [hour_tens, hour_ones, minute_tens, minute_ones].iter().all(|b| b.is_ascii_digit()))
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    room_id: String,
    message_id: String,
}

fn precedes(cursor: &Cursor, other: &Cursor) -> bool {
    (cursor.at, &cursor.id) < (other.at, &other.id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    source_references: Vec<Source>,
    next: Option<Cursor>,
}

#[derive(Deserialize)]
struct Envelope {
    success: bool,
    data: Page,
}

impl Selection {
    fn page(
        &self,
        room: &str,
        cursor: Option<&Cursor>,
        mut call: impl FnMut(Request) -> Call,
    ) -> Result<Page, String> {
        let invalid = "Office did not confirm a complete pending notice selection";
        let mut query = vec![
            ("roomId", room.to_owned()),
            ("before", self.before.as_millisecond().to_string()),
        ];
        if self.humans {
            query.push(("humans", "1".to_owned()));
        }
        if let Some(cursor) = cursor {
            query.extend([
                ("beforeAt", cursor.at.to_string()),
                ("beforeId", cursor.id.clone()),
            ]);
        }
        let (status, raw) = call(Request {
            path: BEFORE_PATH.to_owned(),
            query,
            body: None,
        })?;
        if status != 200 {
            return Err(invalid.to_owned());
        }
        serde_json::from_str::<Envelope>(&raw)
            .ok()
            .filter(|reply| reply.success && reply.data.valid(room))
            .map(|reply| reply.data)
            .ok_or_else(|| invalid.to_owned())
    }

    fn messages(
        &self,
        room: &str,
        mut call: impl FnMut(Request) -> Call,
    ) -> Result<Vec<String>, String> {
        let mut seen = HashSet::new();
        let mut messages = Vec::new();
        let mut cursor: Option<Cursor> = None;
        for _ in 0..MAX_PAGES {
            let page = self.page(room, cursor.as_ref(), &mut call)?;
            messages.extend(
                page.source_references
                    .into_iter()
                    .map(|source| source.message_id)
                    .filter(|id| seen.insert(id.clone())),
            );
            let Some(next) = page.next else {
                return Ok(messages);
            };
            if !self.humans
                || next.at >= self.before.as_millisecond() as u64
                || !segment_allowed(&next.id)
                || cursor.as_ref().is_some_and(|old| !precedes(&next, old))
            {
                break;
            }
            cursor = Some(next);
        }
        Err("Office did not confirm a complete pending notice selection".to_owned())
    }
}

impl Page {
    fn valid(&self, room: &str) -> bool {
        self.source_references.len() <= PAGE_LIMIT
            && self
                .source_references
                .iter()
                .all(|source| source.room_id == room && segment_allowed(&source.message_id))
    }
}

pub(super) fn run(
    options: Options,
    mut call: impl FnMut(Request) -> Call,
) -> Result<Output, String> {
    let selection = options.selection()?;
    let (status, raw) = call(directory_request(false, Some(&selection.selector)))?;
    let room = discovery::resolve(
        &wire::successful_data(status, &raw)?,
        Some(&selection.selector),
    )?;
    let messages = selection.messages(&room.id, &mut call)?;
    if options.dry_run {
        return Ok(Output {
            data: to_raw_value(&json!({"roomId":room.id,"before":selection.before.as_millisecond(),"dryRun":true,"messages":messages})).map_err(|_| "Invalid notice preview")?,
            text: format!(
                "Preview only. {} pending notices before {}.",
                messages.len(),
                selection.before
            ),
            partial: false,
        });
    }
    handle(room.id, messages, &options, selection.before, call)
}

fn handle(
    room: String,
    messages: Vec<String>,
    options: &Options,
    before: Timestamp,
    mut call: impl FnMut(Request) -> Call,
) -> Result<Output, String> {
    let disposition = if options.stale {
        Disposition::Stale
    } else {
        Disposition::Handled
    };
    let total = messages.len();
    let (handled, failed): (Vec<_>, Vec<_>) = messages
        .into_iter()
        .partition(|id| resolve(&room, id, disposition, None, &mut call).is_ok());
    let mut text = if options.stale {
        format!(
            "Set aside {} of {total} pending notices before {before} as stale.",
            handled.len()
        )
    } else {
        format!(
            "Handled {} of {total} pending agent/bot notices before {before}.",
            handled.len()
        )
    };
    if !failed.is_empty() {
        use std::fmt::Write as _;
        let _ = write!(text, " Unconfirmed IDs {failed:?}.");
    }
    Ok(Output {
        data: to_raw_value(&json!({"roomId":room,"before":before.as_millisecond(),"handled":handled,"failed":failed})).map_err(|_| "Invalid bulk notice result")?,
        text,
        partial: !failed.is_empty(),
    })
}
