use super::{CAPACITY, Marks};
use reverie_contracts::js_json::{self, Object, Value};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

pub(super) const BOARD_POSITION: &str = "\0board";

pub struct BoardPosition {
    pub at: f64,
    pub versions: Vec<String>,
}

pub(super) fn board(mark: Mark) -> BoardPosition {
    let versions = serde_json::from_str::<Vec<serde_json::Value>>(&mark.message_id)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|version| match version {
            serde_json::Value::String(id) => Some(id),
            _ => None,
        })
        .collect();
    BoardPosition {
        at: mark.at,
        versions,
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Mark {
    pub message_id: String,
    pub at: f64,
}

pub struct SeenRow {
    pub id: String,
    pub at: f64,
}

pub(super) fn advance(
    marks: &mut Marks,
    session: &str,
    room: &str,
    mark: Mark,
    newer_tie: impl FnOnce(&Mark, &Mark) -> bool,
) -> bool {
    let current = marks.get(session).and_then(|rooms| rooms.get(room));
    if !mark.at.is_finite()
        || current.is_some_and(|prior| {
            mark.at < prior.at || (mark.at == prior.at && !newer_tie(prior, &mark))
        })
    {
        return false;
    }
    if !marks.contains_key(session) && marks.len() >= CAPACITY {
        marks.shift_remove_index(0);
    }
    let rooms = marks.entry(session.to_owned()).or_default();
    rooms.shift_remove(room);
    if rooms.len() >= CAPACITY {
        rooms.shift_remove_index(0);
    }
    rooms.insert(room.to_owned(), mark);
    true
}

/// Observations are the current room rows. Only identities returned by this
/// read are eligible. When timestamps tie, the room's stored order decides.
pub(super) fn seen(
    marks: &mut Marks,
    session: &str,
    room: &str,
    rows: &[SeenRow],
    received: &[String],
) -> bool {
    let mut positions = HashMap::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        positions.entry(row.id.as_str()).or_insert((index, row));
    }
    let eligible: HashSet<_> = received.iter().map(String::as_str).collect();
    let Some((position, row)) = positions
        .values()
        .filter(|(_, row)| eligible.contains(row.id.as_str()) && row.at.is_finite())
        .max_by(|(left, a), (right, b)| {
            a.at.partial_cmp(&b.at)
                .unwrap_or(Ordering::Equal)
                .then(left.cmp(right))
        })
    else {
        return false;
    };
    let mark = Mark {
        at: row.at,
        message_id: row.id.clone(),
    };
    advance(marks, session, room, mark, |prior, _| {
        positions
            .get(prior.message_id.as_str())
            .is_some_and(|(index, _)| index < position)
    })
}

pub(super) fn encode(marks: &Marks) -> Vec<u8> {
    let mut sessions = Object::default();
    for (session, rooms) in marks {
        let mut entries = Object::default();
        for (room, mark) in rooms {
            let mut value = Object::default();
            value.insert(
                "messageId".encode_utf16().collect(),
                Value::String(mark.message_id.encode_utf16().collect()),
            );
            value.insert("at".encode_utf16().collect(), Value::Number(mark.at));
            entries.insert(room.encode_utf16().collect(), Value::Object(value));
        }
        sessions.insert(session.encode_utf16().collect(), Value::Object(entries));
    }
    let mut encoded = String::new();
    js_json::stringify(&Value::Object(sessions), &mut encoded);
    encoded.into_bytes()
}
