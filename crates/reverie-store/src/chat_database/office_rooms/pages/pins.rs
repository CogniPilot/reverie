//! Scoped, read-only pins from the same committed window as recent chat.
use super::{
    super::{
        Audience, Error, MAX_ROW_BYTES, agent_messages::AgentRoom, named_record, project,
        proof::revision, read_catalog,
    },
    message::{Authors, Row},
    page,
};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::{
    chat_interaction::{MAX_PINS, ordered_pins},
    chat_window::MAX_MESSAGES_PER_ROOM,
    office_access::employee::Caller,
};
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::value::{RawValue, to_raw_value};
use std::path::Path;

/// An admitted room and the complete pin selection observed inside its read transaction.
pub struct Pins {
    room: String,
    revision: [u8; 32],
    after: f64,
    view: View,
    rows: Vec<Row>,
}

enum View {
    Employee { owner_evidence: bool },
    Human,
}

#[derive(Serialize)]
struct Payload {
    pins: Vec<Box<RawValue>>,
}

pub fn employee_pins(
    root: &Path,
    caller: &Caller,
    id: &str,
    owner_evidence: bool,
) -> Result<Option<Pins>, Error> {
    read_catalog(root, None, |db| {
        let Some((_, raw)) = named_record(db, id)? else {
            return Ok(None);
        };
        let room: AgentRoom = serde_json::from_str(&raw)?;
        if !room.admits(caller, id) {
            return Ok(None);
        }
        Pins::observe(db, id, &raw, -1.0, View::Employee { owner_evidence }).map(Some)
    })
}

pub fn office_pins(root: &Path, id: &str, audience: Audience) -> Result<Option<Pins>, Error> {
    read_catalog(root, None, |db| {
        let Some((_, raw)) = named_record(db, id)? else {
            return Ok(None);
        };
        let Some(room) = project(id, &raw, audience)? else {
            return Ok(None);
        };
        Pins::observe(db, id, &raw, room.after().max(-1.0), View::Human).map(Some)
    })
}

impl Pins {
    fn observe(
        db: &Connection,
        id: &str,
        raw: &str,
        after: f64,
        view: View,
    ) -> Result<Self, Error> {
        Ok(Self {
            room: id.to_owned(),
            revision: revision(raw),
            after,
            view,
            rows: pinned_rows(db, id, after)?,
        })
    }

    pub fn finish(
        self,
        root: &Path,
        current: impl FnOnce() -> bool,
    ) -> Result<Option<Box<RawValue>>, Error> {
        let pins = match self.view {
            View::Employee { owner_evidence } => {
                page::render(&self.rows, &mut Authors::new(root, owner_evidence), None)?
            }
            View::Human => page::render_bounded(&self.rows, public_pin)?,
        };
        if !read_catalog(root, false, |db| self.same_selection(db))? || !current() {
            return Ok(None);
        }
        Ok(Some(to_raw_value(&Payload { pins })?))
    }

    fn same_selection(&self, db: &Connection) -> Result<bool, Error> {
        if named_record(db, &self.room)?.is_none_or(|(_, raw)| revision(&raw) != self.revision) {
            return Ok(false);
        }
        Ok(pinned_rows(db, &self.room, self.after)?
            .iter()
            .map(Row::digest)
            .eq(self.rows.iter().map(Row::digest)))
    }
}

pub(in crate::chat_database::office_rooms) fn pinned_rows(
    db: &Connection,
    room: &str,
    after: f64,
) -> Result<Vec<Row>, Error> {
    let mut select = db.prepare_cached(
        "SELECT id, at, CASE WHEN length(CAST(data AS BLOB)) <= ?3 THEN data END
         FROM (SELECT id, at, data FROM messages WHERE room_id = ?1
               ORDER BY at DESC, id DESC LIMIT ?2)
         WHERE at > ?4 AND json_type(data, '$.pinned') = 'object' ORDER BY at, id",
    )?;
    let mut cursor = select.query(params![room, MAX_MESSAGES_PER_ROOM, MAX_ROW_BYTES, after])?;
    let mut rows = Vec::new();
    let mut bytes = 0;
    while let Some(row) = cursor.next()? {
        let id: String = row.get(0)?;
        let at = row.get(1)?;
        let raw: Option<String> = row.get(2)?;
        let raw = raw.ok_or(Error::Limit("Office pinned message is too large"))?;
        bytes += raw.len();
        if bytes > page::MAX_WINDOW_BYTES {
            return Err(Error::Limit("Office pinned window is too large"));
        }
        let row = Row::from_raw(room, &id, Some(at), &raw)?;
        if !row.deleted() {
            rows.push(row);
            if rows.len() > MAX_PINS {
                return Err(Error::Limit("Office room has too many pinned messages"));
            }
        }
    }
    let times: Vec<_> = rows.iter().map(pin_time).collect();
    Ok(ordered_pins(&times)
        .into_iter()
        .map(|index| rows[index].clone())
        .collect())
}

fn pin_time(row: &Row) -> Option<f64> {
    let Value::Object(pin) = row.body().get("pinned")? else {
        return None;
    };
    Some(match pin.get("at") {
        Some(Value::Number(at)) => *at,
        _ => 0.0,
    })
}

fn public_pin(row: &Row) -> Result<Box<RawValue>, Error> {
    let mut public = Object::default();
    for key in ["id", "roomId", "at", "text"] {
        if let Some(value) = row.body().get(key) {
            public.set(key, value.clone());
        }
    }
    if let Some(Value::Object(pin)) = row.body().get("pinned") {
        let mut projected = Object::default();
        for key in ["by", "at", "kind"] {
            if let Some(value @ (Value::String(_) | Value::Number(_))) = pin.get(key) {
                projected.set(key, value.clone());
            }
        }
        public.set("pinned", Value::Object(projected));
    }
    let mut author = Object::default();
    if let Some(Value::Object(from)) = row.body().get("from") {
        for key in ["kind", "name"] {
            if let Some(value @ Value::String(_)) = from.get(key) {
                author.set(key, value.clone());
            }
        }
    }
    public.set("from", Value::Object(author));
    let mut output = String::new();
    js_json::stringify(&Value::Object(public), &mut output);
    Ok(RawValue::from_string(output)?)
}
