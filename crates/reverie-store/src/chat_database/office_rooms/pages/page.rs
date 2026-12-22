use super::{
    super::{
        ChatProof, Error, MAX_ROW_BYTES,
        agent_messages::{AgentChatWrite, AgentRoom},
        named_record, read_catalog,
    },
    Presentation, members,
    message::{self, Row},
    phone::Wake,
};
use crate::{
    chat_cursors::{CursorFile, Mark, SeenRow},
    owner_account::office_identity::primary_timezone,
};
use reverie_core::{
    chat_window::{self, MAX_MESSAGES_PER_ROOM},
    office_access::employee::Caller,
};
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::value::RawValue;
use std::{io, path::Path};

pub(super) const MAX_WINDOW_BYTES: usize = 16 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

pub enum PageSelection {
    Recent { since: Option<f64>, limit: f64 },
    Unread { limit: usize },
}

pub struct AgentPage {
    room: AgentRoom,
    prior: Option<Mark>,
    rows: Vec<SeenRow>,
    received: Vec<String>,
    messages: Vec<Row>,
    members: Box<RawValue>,
    more: Option<bool>,
    time_zone: String,
    proof: ChatProof,
    presentation: Presentation,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    messages: Vec<Box<RawValue>>,
    members: Box<RawValue>,
    time_zone: String,
    cursor: Option<Mark>,
    previous_cursor: Option<Mark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    more: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<&'static str>,
}

pub fn agent_page(
    root: &Path,
    caller: &Caller,
    id: &str,
    selection: PageSelection,
    presentation: Presentation,
) -> Result<Option<AgentPage>, Error> {
    let cursor = CursorFile::Seen.read(root).map_err(io::Error::other)?;
    let prior = cursor.mark(caller.session(), id).cloned();
    read_catalog(root, None, |db| {
        let Some((_, raw)) = named_record(db, id)? else {
            return Ok(None);
        };
        let room: AgentRoom = serde_json::from_str(&raw)?;
        if !room.admits(caller, id) {
            return Ok(None);
        }
        let window = window(db, id)?;
        let (indices, more) = select(selection, &window, caller, prior.as_ref());
        let mut proof = ChatProof::default();
        proof.room(id, &raw);
        let messages: Vec<_> = indices.iter().map(|&index| window[index].clone()).collect();
        for row in &messages {
            proof.message(id, &row.id, row.digest());
        }
        if let Some(mark) = prior.as_ref()
            && let Some(row) = window.iter().find(|row| row.id == mark.message_id)
        {
            proof.message(id, &row.id, row.digest());
        }
        let received = indices
            .into_iter()
            .map(|index| window[index].id.clone())
            .collect();
        let rows = window
            .into_iter()
            .map(|row| SeenRow {
                id: row.id,
                at: row.at,
            })
            .collect();
        Ok(Some(AgentPage {
            members: serde_json::value::to_raw_value(&members(&room)?)?,
            room,
            prior,
            messages,
            more,
            rows,
            received,
            time_zone: primary_timezone(root).map_err(io::Error::other)?,
            proof,
            presentation,
        }))
    })
}

pub(in crate::chat_database::office_rooms) fn window(
    db: &Connection,
    room: &str,
) -> Result<Vec<Row>, Error> {
    recent_window(db, room, MAX_MESSAGES_PER_ROOM)
}

pub(in crate::chat_database::office_rooms) fn recent_window(
    db: &Connection,
    room: &str,
    limit: u32,
) -> Result<Vec<Row>, Error> {
    let mut select = db.prepare_cached(
        "SELECT id, at, CASE WHEN length(CAST(data AS BLOB)) <= ?3 THEN data END
         FROM messages WHERE room_id = ?1 ORDER BY at DESC, id DESC LIMIT ?2",
    )?;
    read_window(room, select.query(params![room, limit, MAX_ROW_BYTES])?)
}

/// The rows of the live window at or after a time, in room order.
pub(in crate::chat_database::office_rooms) fn window_from(
    db: &Connection,
    room: &str,
    from: f64,
) -> Result<Vec<Row>, Error> {
    let mut select = db.prepare_cached(
        "SELECT id, at, CASE WHEN length(CAST(data AS BLOB)) <= ?3 THEN data END
         FROM (SELECT id, at, data FROM messages WHERE room_id = ?1
               ORDER BY at DESC, id DESC LIMIT ?2)
         WHERE at >= ?4 ORDER BY at DESC, id DESC",
    )?;
    read_window(
        room,
        select.query(params![room, MAX_MESSAGES_PER_ROOM, MAX_ROW_BYTES, from])?,
    )
}

/// Decode rows read newest first, bounded in bytes, into room order.
fn read_window(room: &str, mut rows: rusqlite::Rows<'_>) -> Result<Vec<Row>, Error> {
    let mut window = Vec::new();
    let mut bytes = 0;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let at = row.get(1)?;
        let raw: Option<String> = row.get(2)?;
        let raw = raw.ok_or(Error::Limit("Office chat message is too large"))?;
        bytes += raw.len();
        if bytes > MAX_WINDOW_BYTES {
            return Err(Error::Limit("Office chat window is too large"));
        }
        window.push(Row::from_raw(room, &id, Some(at), &raw)?);
    }
    window.reverse();
    Ok(window)
}

fn select(
    selection: PageSelection,
    window: &[Row],
    caller: &Caller,
    prior: Option<&Mark>,
) -> (Vec<usize>, Option<bool>) {
    match selection {
        PageSelection::Recent { since, limit } => {
            let times: Vec<_> = window.iter().map(|row| row.at).collect();
            (
                chat_window::recent_indices(&times, since, Some(limit)),
                None,
            )
        }
        PageSelection::Unread { limit } => {
            let rows: Vec<_> = window.iter().map(Row::view).collect();
            let prior = prior.map(|mark| chat_window::Cursor {
                id: &mark.message_id,
                at: mark.at,
            });
            let page = chat_window::unread_page(&rows, caller.session(), prior, limit);
            (page.indices, Some(page.more))
        }
    }
}

pub(super) fn render(
    window: &[Row],
    authors: &mut message::Authors<'_>,
    wake: Option<&Wake<'_>>,
) -> Result<Vec<Box<RawValue>>, Error> {
    render_bounded(window, |row| row.render(authors, wake))
}

pub(super) fn render_bounded(
    window: &[Row],
    mut render: impl FnMut(&Row) -> Result<Box<RawValue>, Error>,
) -> Result<Vec<Box<RawValue>>, Error> {
    let mut bytes = 0;
    let mut result = Vec::with_capacity(window.len());
    for row in window {
        let message = render(row)?;
        bytes += message.get().len();
        if bytes > MAX_RESPONSE_BYTES {
            return Err(Error::Limit("Office chat page is too large"));
        }
        result.push(message);
    }
    Ok(result)
}

impl AgentPage {
    pub fn finish(
        self,
        root: &Path,
        caller: &Caller,
        current: impl FnOnce() -> bool,
    ) -> Result<Option<Box<RawValue>>, Error> {
        let chat = AgentChatWrite::open(root, caller)?;
        if !chat.covers(&self.proof)? {
            return Ok(None);
        }
        // Resolve the author's current account only once the live worker and
        // sealed page have been confirmed.
        let wake = Wake::read(
            root,
            caller,
            &self.room,
            self.presentation.phone_at,
            &self.messages,
        );
        let messages = render(
            &self.messages,
            &mut message::Authors::new(root, self.presentation.owner_evidence),
            wake.as_ref(),
        )?;
        let cursor = if self.received.is_empty() {
            let current_seen = CursorFile::Seen.read(root).map_err(io::Error::other)?;
            if current_seen.mark(caller.session(), &self.room.id) != self.prior.as_ref()
                || !current()
                || !chat.current()
            {
                return Ok(None);
            }
            self.prior.clone()
        } else {
            CursorFile::publish_page(
                root,
                caller.session(),
                &self.room.id,
                self.prior.as_ref(),
                &self.rows,
                &self.received,
                || current() && chat.current(),
            )
            .map_err(io::Error::other)?
        };
        Ok(Some(serde_json::value::to_raw_value(&Payload {
            messages,
            members: self.members,
            time_zone: self.time_zone,
            cursor,
            previous_cursor: self.prior,
            more: self.more,
            source: self.more.map(|_| "recent-only"),
        })?))
    }
}
