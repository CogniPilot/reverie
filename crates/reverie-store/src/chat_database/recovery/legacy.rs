use super::{
    Counts, Error, Journal, Key, Kind, Messages, RoomRecord, Store, canonical, refuse_existing,
    remember, remember_line, seed, units,
};
use crate::chat_journal::MAX_DEPTH;
use reverie_contracts::js_json::{self, Object, Value};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::Path,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    ok: bool,
    problems: Vec<String>,
    rooms: Vec<ImportRoom>,
    orphan_messages: usize,
    torn_lines: usize,
    totals: Counts,
}

#[derive(Serialize)]
struct ImportRoom {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    members: usize,
    json: usize,
    archive: usize,
    db: usize,
    ok: bool,
}

struct LegacyRoom<'a> {
    id: &'a [u16],
    name: Option<String>,
    members: usize,
    messages: &'a [Value],
    row: RoomRecord,
}

pub fn import_legacy(
    json: &Path,
    archive: &Path,
    destination: &Path,
) -> Result<ImportReport, Error> {
    let file = load(json)?;
    let rooms = parse_rooms(&file, json)?;
    refuse_existing(destination)?;
    let journal = Journal::read(archive)?;
    let mut messages = Messages::new();
    for line in journal.standing().filter(|line| line.kind == Kind::Message) {
        remember_line(&mut messages, line)?;
    }
    let archived = messages
        .iter()
        .map(|(room, records)| (room.clone(), records.len()))
        .collect();
    for room in &rooms {
        for message in room.messages {
            remember(&mut messages, room.id, message)?;
        }
    }
    let rows = rooms
        .iter()
        .map(|room| RoomRecord {
            id: room.row.id.clone(),
            data: room.row.data.clone(),
        })
        .collect();
    let db = seed(destination, rows, &messages, &journal)?;
    report(&db, &rooms, &messages, &archived, journal.torn)
}

fn load(path: &Path) -> Result<Value, Error> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Value::Array(vec![])),
        Err(error) => return Err(error.into()),
    };
    js_json::parse(&String::from_utf8_lossy(&bytes), MAX_DEPTH).map_err(|error| {
        Error::Refused(format!(
            "{} is not readable chat JSON ({error:?})",
            path.display()
        ))
    })
}

fn parse_rooms<'a>(value: &'a Value, path: &Path) -> Result<Vec<LegacyRoom<'a>>, Error> {
    let Value::Array(items) = value else {
        return Err(Error::Refused(format!(
            "{} is not a list of rooms",
            path.display()
        )));
    };
    items
        .iter()
        .map(|room| {
            parse_room(room).ok_or_else(|| {
                let preview: String = canonical(room).chars().take(120).collect();
                Error::Refused(format!(
                    "{} holds a room this importer does not understand: {preview}",
                    path.display()
                ))
            })
        })
        .collect()
}

fn parse_room(value: &Value) -> Option<LegacyRoom<'_>> {
    let Value::Object(object) = value else {
        return None;
    };
    let id = units(object.get("id"))?;
    let name = units(object.get("name")).map(String::from_utf16_lossy);
    let Value::Array(members) = object.get("members")? else {
        return None;
    };
    let Value::Array(messages) = object.get("messages")? else {
        return None;
    };
    let mut fields = Object::default();
    for (key, child) in object.entries() {
        if !key.iter().copied().eq("messages".encode_utf16()) {
            fields.insert(key.clone(), child.clone());
        }
    }
    let row = RoomRecord {
        id: String::from_utf16_lossy(id),
        data: canonical(&Value::Object(fields)),
    };
    Some(LegacyRoom {
        id,
        name,
        members: members.len(),
        messages,
        row,
    })
}

struct Verification<'a> {
    rooms: HashMap<&'a str, &'a str>,
    messages: HashMap<&'a str, HashSet<&'a str>>,
}

fn report(
    db: &Store,
    rooms: &[LegacyRoom<'_>],
    messages: &Messages<'_>,
    archived: &HashMap<Key, usize>,
    torn: usize,
) -> Result<ImportReport, Error> {
    let contents = db.contents()?;
    let mut stored = Verification {
        rooms: contents
            .rooms
            .iter()
            .map(|row| (row.id.as_str(), row.data.as_str()))
            .collect(),
        messages: HashMap::new(),
    };
    for row in &contents.messages {
        stored
            .messages
            .entry(&row.room_id)
            .or_default()
            .insert(&row.id);
    }
    let mut problems = Vec::new();
    let room_reports = rooms
        .iter()
        .map(|room| {
            report_room(
                room,
                messages,
                archived.get(room.id).copied().unwrap_or_default(),
                &stored,
                &mut problems,
            )
        })
        .collect();
    if stored.rooms.len() != rooms.len() {
        problems.push(format!(
            "{} rooms in the database, {} in chatrooms.json",
            stored.rooms.len(),
            rooms.len()
        ));
    }
    let orphan_messages = check_orphans(rooms, messages, &stored, &mut problems);
    let totals = db.counts()?;
    let expected = messages
        .values()
        .map(indexmap::IndexMap::len)
        .sum::<usize>();
    if totals.messages != expected as i64 {
        problems.push(format!(
            "{} messages in the database, {expected} expected",
            totals.messages
        ));
    }
    Ok(ImportReport {
        ok: problems.is_empty(),
        problems,
        rooms: room_reports,
        orphan_messages,
        torn_lines: torn,
        totals,
    })
}

fn check_orphans(
    rooms: &[LegacyRoom<'_>],
    messages: &Messages<'_>,
    stored: &Verification<'_>,
    problems: &mut Vec<String>,
) -> usize {
    let room_ids: HashSet<_> = rooms.iter().map(|room| room.id).collect();
    let mut orphan_messages = 0;
    for (room, expected) in messages {
        if !room_ids.contains(room.as_slice()) {
            orphan_messages += expected.len();
            let id = String::from_utf16_lossy(room);
            if stored.messages.get(id.as_str()).map_or(0, HashSet::len) != expected.len() {
                problems.push(format!(
                    "archived messages of removed room {id}: not all imported"
                ));
            }
        }
    }
    orphan_messages
}

fn report_room(
    room: &LegacyRoom<'_>,
    messages: &Messages<'_>,
    archived: usize,
    stored: &Verification<'_>,
    problems: &mut Vec<String>,
) -> ImportRoom {
    let id = room.row.id.as_str();
    let expected = messages.get(room.id);
    let observed = stored.messages.get(id);
    let want = expected.map_or(0, indexmap::IndexMap::len);
    let got = observed.map_or(0, HashSet::len);
    let same_room = stored.rooms.get(id).copied() == Some(room.row.data.as_str());
    let same_ids = want == got
        && expected.is_none_or(|expected| {
            observed.is_some_and(|observed| {
                expected
                    .keys()
                    .all(|id| observed.contains(String::from_utf16_lossy(id).as_str()))
            })
        });
    let unique: HashSet<_> = room
        .messages
        .iter()
        .filter_map(|message| super::identifier(message, "Chat message has no identity").ok())
        .collect();
    let distinct_ids = unique.len() == room.messages.len();
    let name = room.name.as_deref().unwrap_or("undefined");
    if !distinct_ids {
        problems.push(format!(
            "room {id} ({name}): chatrooms.json repeats a message id"
        ));
    }
    if !same_room {
        problems.push(format!(
            "room {id} ({name}): room row differs from chatrooms.json"
        ));
    }
    if !same_ids {
        problems.push(format!(
            "room {id} ({name}): {got} message ids in the database, {want} expected"
        ));
    }
    ImportRoom {
        id: id.to_owned(),
        name: room.name.clone(),
        members: room.members,
        json: room.messages.len(),
        archive: archived,
        db: got,
        ok: same_room && same_ids && distinct_ids,
    }
}
