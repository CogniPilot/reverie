//! Which messages of the live window a room view counts, and which it carries.
use super::super::{Error, pages::Row, pages::window_from};
use super::ConsoleWindow;
use crate::chat_journal::truthy;
use reverie_contracts::js_json::{Object, Value};
use reverie_core::chat_window::{MAX_MESSAGES_PER_ROOM, recent_indices};
use rusqlite::{Connection, params};
use std::collections::HashMap;

/// One message of the live window. The window is held in room order.
pub(super) struct Key {
    pub(super) id: String,
    pub(super) at: f64,
}

pub(super) fn keys(db: &Connection, room: &str) -> Result<Vec<Key>, Error> {
    let mut select = db.prepare_cached(
        "SELECT id, at FROM messages WHERE room_id = ?1 ORDER BY at DESC, id DESC LIMIT ?2",
    )?;
    let mut keys = select
        .query_map(params![room, MAX_MESSAGES_PER_ROOM], |row| {
            Ok(Key {
                id: row.get(0)?,
                at: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    keys.reverse();
    Ok(keys)
}

/// Positions in the window: where the viewer's history starts, the messages the view
/// carries, and where the unread messages start.
pub(super) struct Selection {
    pub(super) visible: usize,
    pub(super) page: Vec<usize>,
    pub(super) unread: usize,
}

impl Selection {
    /// `after` is the owner's cleared-history cutoff in a personal conversation.
    pub(super) fn new(
        keys: &[Key],
        after: Option<f64>,
        read_at: f64,
        window: ConsoleWindow,
    ) -> Self {
        let visible = after.map_or(0, |after| keys.partition_point(|key| key.at <= after));
        let times: Vec<_> = keys.iter().map(|key| key.at).collect();
        let since = match after {
            Some(after) => Some(window.since.unwrap_or(-1.0).max(after)),
            None => window.since,
        };
        Self {
            visible,
            page: recent_indices(&times, since, window.limit),
            unread: keys.partition_point(|key| key.at <= read_at).max(visible),
        }
    }

    /// The earliest window position whose message body the view reads.
    fn first_read(&self, len: usize) -> Option<usize> {
        let unread = (self.unread < len).then_some(self.unread);
        self.page.first().copied().into_iter().chain(unread).min()
    }
}

/// The bodies of the selected messages, read once.
pub(super) struct Rows(HashMap<String, Row>);

impl Rows {
    pub(super) fn read(
        db: &Connection,
        room: &str,
        keys: &[Key],
        selection: &Selection,
    ) -> Result<Self, Error> {
        let Some(first) = selection.first_read(keys.len()) else {
            return Ok(Self(HashMap::new()));
        };
        Ok(Self(
            window_from(db, room, keys[first].at)?
                .into_iter()
                .map(|row| (row.id.clone(), row))
                .collect(),
        ))
    }

    pub(super) fn get(&self, key: &Key) -> Result<&Row, Error> {
        self.0
            .get(&key.id)
            .ok_or_else(|| Error::Refused("Office chat window changed during the read".into()))
    }
}

/// A message as the chat shows it. Phone wake targets stay in the store, and a
/// tombstone keeps its file references there for a restore but never shows them.
pub(super) fn shown(row: &Row) -> Value {
    let mut message = row.body().clone();
    message.remove_named("phoneWakes");
    if let Some(Value::Object(tombstone)) = message.get("deleted")
        && truthy(tombstone.get("attachments"))
    {
        let mut public = Object::default();
        for key in ["at", "by"] {
            if let Some(value) = tombstone.get(key) {
                public.set(key, value.clone());
            }
        }
        message.set("deleted", Value::Object(public));
    }
    Value::Object(message)
}
