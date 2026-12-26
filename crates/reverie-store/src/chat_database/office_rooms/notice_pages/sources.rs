use super::{
    Caller, ChatProof, Cursor, DeliveryState, Disposition, Error, HashMap, NoticeSelection, Read,
    RetiredSenders, Row, project::Entry,
};
use crate::{
    chat_database::{
        Cursor as StoredCursor, NoticeBudget,
        office_rooms::pages::{text, window},
        read::read_notice_page,
    },
    chat_journal::truthy,
};
use reverie_contracts::{
    chat_notice::epoch_ms,
    js_json::{Object, Value},
    pane_text::{Style, quote},
};
use rusqlite::Connection;
use std::io;

pub(super) struct Page {
    pub(super) candidates: Vec<Row>,
    answers: Vec<Row>,
    pub(super) continuation: Option<Cursor>,
    pub(super) incomplete: bool,
}

impl Page {
    pub(super) fn read(
        db: &Connection,
        room: &str,
        selection: &NoticeSelection,
    ) -> Result<Self, Error> {
        let mut recent = if selection.recent() {
            window(db, room)?
        } else {
            Vec::new()
        };
        let mut page = Self {
            candidates: Vec::new(),
            answers: Vec::new(),
            continuation: None,
            incomplete: false,
        };
        if selection.archive() {
            page.archive(db, room, selection.cursor())?;
        }
        page.candidates.retain(|row| matches_scope(row, selection));
        let archived: std::collections::HashSet<_> =
            page.candidates.iter().map(|row| row.id.clone()).collect();
        page.candidates.extend(
            recent
                .iter()
                .filter(|row| !archived.contains(&row.id) && matches_scope(row, selection))
                .cloned(),
        );
        page.answers.append(&mut recent);
        Ok(page)
    }

    fn archive(
        &mut self,
        db: &Connection,
        room: &str,
        before: Option<Cursor>,
    ) -> Result<(), Error> {
        let to_stored = |cursor: &Cursor| StoredCursor {
            at: cursor.at as f64,
            id: cursor.id.clone(),
        };
        let page = read_notice_page(
            db,
            room,
            NoticeBudget {
                rows: 1000,
                reply_rows: Some(1000),
                bytes: 8 * 1024 * 1024,
            },
            before.as_ref().map(to_stored),
        )?;
        self.incomplete = !page.answers_complete || (!page.complete && page.before.is_none());
        if let Some(next) = page.before {
            let at = epoch_ms(&next.at.to_string())
                .ok_or(Error::Limit("Invalid notice continuation"))?;
            if before.as_ref().is_some_and(|previous| {
                (at, next.id.as_str()) >= (previous.at, previous.id.as_str())
            }) {
                return Err(Error::Limit("Office notice history cannot advance"));
            }
            self.continuation = Some(Cursor { at, id: next.id });
        }
        for wire in page.messages {
            self.candidates.push(Row::from_history(room, &wire)?);
        }
        for wire in page.replies {
            self.answers.push(Row::from_history(room, &wire)?);
        }
        Ok(())
    }

    pub(super) fn seek_mark<'a>(
        &self,
        mark: Option<&'a crate::chat_cursors::Mark>,
    ) -> Option<(&'a crate::chat_cursors::Mark, bool)> {
        mark.map(|mark| {
            let anchor = self
                .candidates
                .iter()
                .chain(&self.answers)
                .any(|row| row.id == mark.message_id);
            (mark, anchor)
        })
    }
}

impl Entry {
    pub(super) fn observe(
        row: &Row,
        replies: &Replies,
        read: &Read,
        coverage: Option<(&crate::chat_cursors::Mark, bool)>,
        selection: &NoticeSelection,
        evidence: super::super::notice_read::Evidence,
        digest: Option<String>,
    ) -> Result<Option<Entry>, Error> {
        let linked = replies.0.get(&row.id);
        let edited = truthy(row.body().get("edited"));
        let disposition = evidence.disposition.or_else(|| {
            // An invalidated explicit replacement wins over any older linked reply.
            (!evidence.matching
                && !edited
                && linked
                    .and_then(|reply| reply.at)
                    .is_some_and(|at| at >= row.at))
            .then_some(Disposition::Handled)
        });
        let status = read.deliveries.get(&row.id);
        let held = status == Some(&DeliveryState::Uncertain);
        let stale_page = matches!(selection, NoticeSelection::History { stale: true, .. });
        let visible = match selection {
            NoticeSelection::History { stale: true, .. } => disposition == Some(Disposition::Stale),
            NoticeSelection::History { .. } => disposition.is_none() || held,
            NoticeSelection::Bulk { .. } => disposition.is_none(),
        };
        if !visible {
            return Ok(None);
        }
        let pending_version = disposition.is_none()
            && (edited || evidence.has_records || linked.is_some() || owner(row));
        let state = match status {
            Some(DeliveryState::Uncertain) => "delivery-unconfirmed",
            _ if pending_version => "reply-pending",
            Some(DeliveryState::Queued) => "queued",
            None => "unread",
        };
        if !stale_page && state == "unread" && below(coverage, row) {
            return Ok(None);
        }
        let digest = digest.ok_or_else(|| Error::Refused("Invalid notice source".into()))?;
        Ok(Some(Self::project(row, disposition, state, digest)?))
    }

    fn project(
        row: &Row,
        disposition: Option<Disposition>,
        state: &'static str,
        digest: String,
    ) -> Result<Entry, Error> {
        let from = author(row)?;
        let sender = sanitized(from.get("name"), 40);
        let excerpt = sanitized(row.body().get("text"), 180);
        Ok(Entry {
            id: row.id.clone(),
            at: row.at,
            disposition,
            state,
            digest,
            sender,
            excerpt,
        })
    }
}

fn below(mark: Option<(&crate::chat_cursors::Mark, bool)>, row: &Row) -> bool {
    mark.is_some_and(|(mark, anchor)| {
        row.at < mark.at || (anchor && row.at == mark.at && row.id <= mark.message_id)
    })
}

fn matches_scope(row: &Row, selection: &NoticeSelection) -> bool {
    match selection {
        NoticeSelection::History { .. } => owner(row),
        NoticeSelection::Bulk { cutoff, humans, .. } => {
            row.at < *cutoff as f64
                && author(row)
                    .ok()
                    .is_some_and(|from| match text(from, "kind").as_deref() {
                        Some("agent" | "bot") => true,
                        Some("user" | "human") => *humans,
                        _ => false,
                    })
        }
    }
}

fn owner(row: &Row) -> bool {
    author(row).ok().is_some_and(|from| {
        text(from, "kind").as_deref() == Some("user")
            && matches!(
                text(from, "mark").as_deref(),
                Some("owner_typed" | "owner_spoken")
            )
    })
}

pub(super) fn mine(row: &Row, caller: &Caller, retired: &RetiredSenders) -> Result<bool, Error> {
    let from = author(row)?;
    if text(from, "kind").as_deref() != Some("agent") {
        return Ok(false);
    }
    if text(from, "employeeId").as_deref() == Some(caller.employee())
        || text(from, "sessionId").as_deref() == Some(caller.session())
    {
        return Ok(true);
    }
    retired
        .own_predecessor(from, caller)
        .map_err(io::Error::other)
        .map_err(Error::from)
}

fn author(row: &Row) -> Result<&Object, Error> {
    match row.body().get("from") {
        Some(Value::Object(from)) => Ok(from),
        _ => Err(Error::Refused("Invalid notice author".into())),
    }
}

fn sanitized(value: Option<&Value>, limit: usize) -> String {
    match value {
        Some(Value::String(units)) => quote(units, limit, Style::Strict),
        _ => String::new(),
    }
}

#[derive(Default)]
struct Reply {
    at: Option<f64>,
}

pub(super) struct Replies(HashMap<String, Reply>);

impl Replies {
    pub(super) fn read(
        page: &Page,
        caller: &Caller,
        retired: &RetiredSenders,
        room: &str,
        proof: &mut ChatProof,
    ) -> Result<Self, Error> {
        let mut replies: HashMap<String, Reply> = HashMap::new();
        for row in &page.answers {
            let Some(target) = text(row.body(), "replyTo") else {
                continue;
            };
            if !own_reply(row, caller, retired)? {
                continue;
            }
            proof.message(room, &row.id, row.digest());
            let also = match row.body().get("alsoAnswers") {
                Some(Value::Array(ids)) => ids.as_slice(),
                _ => &[],
            };
            let possible = (!row.deleted() && !truthy(row.body().get("edited"))).then_some(row.at);
            let targets =
                std::iter::once(target).chain(also.iter().filter_map(|value| match value {
                    Value::String(id) => String::from_utf16(id).ok(),
                    _ => None,
                }));
            for target in targets {
                let reply = replies.entry(target).or_default();
                reply.at = reply.at.into_iter().chain(possible).max_by(f64::total_cmp);
            }
        }
        Ok(Self(replies))
    }
}

fn own_reply(row: &Row, caller: &Caller, retired: &RetiredSenders) -> Result<bool, Error> {
    let from = author(row)?;
    if text(from, "kind").as_deref() != Some("agent")
        || text(from, "employeeId").is_some_and(|id| id != caller.employee())
    {
        return Ok(false);
    }
    let Some(session) = text(from, "sessionId") else {
        return Ok(false);
    };
    if session == caller.session() {
        return Ok(true);
    }
    Ok(retired
        .predecessor(&session, caller)
        .map_err(io::Error::other)?)
}
