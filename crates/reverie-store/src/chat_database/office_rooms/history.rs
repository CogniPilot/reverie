//! Recent human-facing chat with private message and member fields omitted at the source.
use super::{Audience, Error, MAX_ROW_BYTES, Room, named_record, project, read_catalog};
use crate::chat_journal::{MAX_DEPTH, truthy};
use reverie_contracts::js_json::{self, Value};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use std::path::Path;

const PAGE: i64 = 200;
const MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;

pub struct History {
    pub room: Room,
    pub members: Vec<Member>,
    pub messages: Vec<Message>,
    pub history_after: Option<i64>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub session_id: String,
    #[serde(
        rename(deserialize = "lastName"),
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<Box<RawValue>>,
}

#[derive(Serialize)]
pub struct Message {
    id: String,
    at: f64,
    text: Box<RawValue>,
    deleted: bool,
    from: Sender,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMessage {
    id: String,
    room_id: String,
    at: Box<RawValue>,
    text: Option<Box<RawValue>>,
    deleted: Option<Box<RawValue>>,
    from: Sender,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Sender {
    kind: String,
    name: Box<RawValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    human_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    access: Option<String>,
}

pub fn history(root: &Path, id: &str, audience: Audience) -> Result<Option<History>, Error> {
    read_catalog(root, None, |db| {
        let Some((_, data)) = named_record(db, id)? else {
            return Ok(None);
        };
        let Some(room) = project(id, &data, audience)? else {
            return Ok(None);
        };
        let mut members = room.members()?;
        for member in &mut members {
            if member.name.as_deref().is_some_and(|raw| !is_text(raw)) {
                member.name = None;
            }
        }
        Ok(Some(History {
            messages: recent(db, id, room.after())?,
            history_after: room.direct.as_ref().map(|direct| direct.after as i64),
            room: room.room,
            members,
        }))
    })
}

fn recent(db: &Connection, room: &str, after: f64) -> Result<Vec<Message>, Error> {
    let mut statement = db.prepare(
        "SELECT id, at, CASE WHEN length(CAST(data AS BLOB)) <= ?1 THEN data END
         FROM messages WHERE room_id = ?2 AND at > ?3 ORDER BY at DESC, id DESC LIMIT ?4",
    )?;
    let mut rows = statement.query(params![MAX_ROW_BYTES, room, after, PAGE])?;
    let mut messages = Vec::new();
    let mut bytes = 0;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let at = row.get(1)?;
        let raw: Option<String> = row.get(2)?;
        let raw = raw.ok_or(Error::Limit("Office message metadata is too large"))?;
        bytes += raw.len();
        if bytes > MAX_PAGE_BYTES {
            return Err(Error::Limit("Office history page is too large"));
        }
        messages.push(message(room, &id, at, &raw)?);
    }
    messages.reverse();
    Ok(messages)
}

fn message(room: &str, id: &str, at: f64, raw: &str) -> Result<Message, Error> {
    let RawMessage {
        id: stored_id,
        room_id,
        at: stored_at,
        text,
        deleted,
        mut from,
    } = serde_json::from_str(raw)?;
    if room_id != room
        || stored_id != id
        || !matches!(js_json::parse(stored_at.get(), 1), Ok(Value::Number(number)) if number == at)
        || !at.is_finite()
        || !is_text(&from.name)
    {
        return Err(Error::Refused(
            "Office message key or author is invalid".into(),
        ));
    }
    let tombstone = deleted
        .as_deref()
        .map(|raw| js_json::parse(raw.get(), MAX_DEPTH))
        .transpose()
        .map_err(|_| Error::Refused("Invalid Office tombstone".into()))?;
    let deleted = truthy(tombstone.as_ref());
    let text = if deleted {
        to_raw_value("")?
    } else {
        text.filter(|raw| is_text(raw))
            .ok_or_else(|| Error::Refused("Invalid Office message text".into()))?
    };
    if !matches!(from.kind.as_str(), "human" | "user") {
        from.human_id = None;
    }
    if from.kind != "human" {
        from.access = None;
    }
    Ok(Message {
        id: stored_id,
        at,
        text,
        deleted,
        from,
    })
}

fn is_text(raw: &RawValue) -> bool {
    matches!(js_json::parse(raw.get(), 1), Ok(Value::String(_)))
}
