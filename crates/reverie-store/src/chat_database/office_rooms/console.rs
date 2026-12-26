//! The primary owner's room list and room view, as the console's chat app reads them.
mod employees;
mod history;
mod seats;
mod unread;
mod window;

use super::{
    Audience, Error,
    pages::window_from,
    post::{StoredRoom, direct, encode, room_identity, room_settings, text},
    project, read_catalog, visit_rooms,
};
pub use history::{ConsoleHistory, HistoryPage, console_history};
use reverie_contracts::js_json::{Object, Value};
use rusqlite::Connection;
use seats::Sessions;
use serde_json::value::RawValue;
use std::path::Path;
use unread::{OwnerNames, Unread};
use window::{Rows, Selection};

/// The message tail a room view carries: the messages after `since`, at most `limit` of them.
#[derive(Clone, Copy)]
pub struct ConsoleWindow {
    pub since: Option<f64>,
    pub limit: Option<f64>,
}

/// What the caller observed when it asked: the time, for phone modes that lapse, and the pane
/// listing of the Office's tmux server when it could be read, for the sessions that are running.
#[derive(Clone, Copy)]
pub struct ConsoleMoment<'a> {
    pub now: f64,
    pub panes: Option<&'a str>,
}

/// Every room of the primary Office with its newest message, and the owner's names.
pub struct ConsoleDirectory {
    pub owner_names: Vec<Box<RawValue>>,
    pub rooms: Vec<Box<RawValue>>,
}

/// What a room view needs from outside the room: the owner's names and the seats' sessions.
struct Viewer<'a> {
    names: OwnerNames,
    sessions: Sessions<'a>,
}

impl<'a> Viewer<'a> {
    fn read(root: &Path, moment: ConsoleMoment<'a>) -> Self {
        Self {
            names: OwnerNames::read(root),
            sessions: Sessions::read(root, moment),
        }
    }
}

/// One room as the primary owner's chat app opens it. An archived room and a
/// conversation between agents are the owner's to read, as they are in the console.
pub fn console_room(
    root: &Path,
    id: &str,
    window: ConsoleWindow,
    moment: ConsoleMoment<'_>,
) -> Result<Option<Box<RawValue>>, Error> {
    let viewer = Viewer::read(root, moment);
    read_catalog(root, None, |db| {
        let Some(stored) = StoredRoom::read(db, id)? else {
            return Ok(None);
        };
        let view = room_view(db, &stored, window, &viewer)?;
        Ok(Some(RawValue::from_string(encode(&Value::Object(view)))?))
    })
}

pub fn console_rooms(root: &Path, moment: ConsoleMoment<'_>) -> Result<ConsoleDirectory, Error> {
    let viewer = Viewer::read(root, moment);
    let newest = ConsoleWindow {
        since: None,
        limit: Some(1.0),
    };
    let rooms = read_catalog(root, Vec::new(), |db| {
        let mut rooms = Vec::new();
        visit_rooms(db, |id, sequence, raw| {
            let Some(stored) = StoredRoom::decode(id, raw.to_owned())? else {
                return Ok(());
            };
            let created = number(stored.record.get("createdAt"));
            let listed = listed(room_view(db, &stored, newest, &viewer)?);
            let listed = RawValue::from_string(encode(&Value::Object(listed)))?;
            rooms.push((created, sequence, listed));
            Ok(())
        })?;
        Ok(rooms)
    })?;
    Ok(ConsoleDirectory {
        owner_names: viewer.names.listed()?,
        rooms: in_creation_order(rooms),
    })
}

fn in_creation_order(mut rooms: Vec<(f64, i64, Box<RawValue>)>) -> Vec<Box<RawValue>> {
    rooms.sort_by(|(left, first, _), (right, second, _)| {
        left.total_cmp(right).then(first.cmp(second))
    });
    rooms.into_iter().map(|(_, _, room)| room).collect()
}

/// A list row carries the newest message in place of the message tail.
fn listed(mut view: Object) -> Object {
    let newest = match view.remove_named("messages") {
        Some(Value::Array(mut messages)) if !messages.is_empty() => messages.swap_remove(0),
        _ => Value::Null,
    };
    view.set("lastMessage", newest);
    view
}

fn room_view(
    db: &Connection,
    stored: &StoredRoom,
    window: ConsoleWindow,
    viewer: &Viewer<'_>,
) -> Result<Object, Error> {
    let record = &stored.record;
    // Only the owner's own conversation has a cleared-history cutoff.
    let personal = project(&stored.id, &stored.raw, Audience::PrimaryOwner)?
        .and_then(|room| room.direct)
        .map(|conversation| conversation.after);
    let read_at = number(record.get("userReadAt"));
    let keys = window::keys(db, &stored.id)?;
    let selection = Selection::new(&keys, personal, read_at, window);
    let rows = Rows::read(db, &stored.id, &keys, &selection)?;
    let messages = selection
        .page
        .iter()
        .map(|&at| rows.get(&keys[at]).map(window::shown))
        .collect::<Result<_, _>>()?;
    // A conversation between agents is not the owner's to be notified about.
    let unread = if direct(record) && personal.is_none() {
        Unread::default()
    } else {
        let after_cursor = keys[selection.unread..]
            .iter()
            .map(|key| rows.get(key))
            .collect::<Result<Vec<_>, _>>()?;
        Unread::count(after_cursor.into_iter(), personal.is_some(), &viewer.names)
    };
    let visible = &keys[selection.visible..];
    let mut view = room_identity(record);
    view.set("members", viewer.sessions.views(record)?);
    view.set("messages", Value::Array(messages));
    view.set("messageCount", Value::Number(visible.len() as f64));
    if let Some(last) = visible.last() {
        view.set("lastMessageAt", Value::Number(last.at));
    }
    room_settings(&mut view, record);
    view.set("unread", Value::Number(unread.unread as f64));
    view.set("mentions", Value::Number(unread.mentions as f64));
    if let Some(after) = personal {
        view.set("canClearHistory", Value::Bool(true));
        view.set("historyAfter", Value::Number(after));
        view.set("historyViewerId", text("owner"));
    }
    Ok(view)
}

/// The time of the newest message a read cursor may reach, or the room's creation.
pub(super) fn newest(db: &Connection, stored: &StoredRoom) -> Result<f64, Error> {
    Ok(match window::keys(db, &stored.id)?.last() {
        Some(newest) => newest.at,
        None => number(stored.record.get("createdAt")),
    })
}

/// The read cursor of a room record and what the room holds after it. The console
/// counts the whole window here, a cleared conversation included.
pub(super) fn read_receipt(
    db: &Connection,
    root: &Path,
    stored: &StoredRoom,
    record: &Object,
) -> Result<Box<RawValue>, Error> {
    let cursor = number(record.get("userReadAt"));
    let personal = project(&stored.id, &stored.raw, Audience::PrimaryOwner)?
        .is_some_and(|room| room.direct.is_some());
    let keys = window::keys(db, &stored.id)?;
    let first = keys.get(keys.partition_point(|key| key.at <= cursor));
    let unread = match first {
        Some(first) if personal || !direct(record) => Unread::count(
            window_from(db, &stored.id, first.at)?.iter(),
            personal,
            &OwnerNames::read(root),
        ),
        _ => Unread::default(),
    };
    let mut receipt = Object::default();
    receipt.set("userReadAt", Value::Number(cursor));
    receipt.set("unread", Value::Number(unread.unread as f64));
    receipt.set("mentions", Value::Number(unread.mentions as f64));
    Ok(RawValue::from_string(encode(&Value::Object(receipt)))?)
}

fn number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(value)) => *value,
        _ => 0.0,
    }
}
