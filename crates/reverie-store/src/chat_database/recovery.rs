mod legacy;
#[cfg(test)]
mod tests;

pub use legacy::{ImportReport, import_legacy};

use super::{
    Batch, Counts, Error, IndexText, MessageRecord, RoomRecord, Source, Store, WriteMode,
    check_current, connect, create_private, observed_txns,
};
use crate::chat_journal::{
    Journal, Kind, field, number, time_order, truthy, units, unvoided_transactions,
};
use indexmap::IndexMap;
use reverie_contracts::js_json::{self, Value};
use rusqlite::OpenFlags;
use serde::Serialize;
use std::{fs, io, path::Path};

type Key = Vec<u16>;
type Messages<'a> = IndexMap<Key, IndexMap<Key, &'a Value>>;

/// Check receipts without borrowing the write connection or holding a SQLite
/// read transaction while parsing the archive.
pub fn orphan_transactions(source: &Source, archive: &Path) -> Result<Vec<String>, Error> {
    let ids = unvoided_transactions(archive)?;
    if ids.is_empty() {
        return Ok(ids);
    }
    let (reader, selected) = connect(&source.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if selected != *source {
        return Err(Error::Replaced);
    }
    let missing = observed_txns(&reader, &ids, false)?;
    check_current(&source.path, source, &reader)?;
    Ok(missing)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RebuildReport {
    #[serde(flatten)]
    counts: Counts,
    torn_lines: usize,
}

pub fn rebuild_from_archive(archive: &Path, destination: &Path) -> Result<RebuildReport, Error> {
    refuse_existing(destination)?;
    let journal = Journal::read(archive)?;
    let (rooms, messages) = replay(&journal)?;
    let db = seed(destination, rooms, &messages, &journal)?;
    Ok(RebuildReport {
        counts: db.counts()?,
        torn_lines: journal.torn,
    })
}

fn replay(journal: &Journal) -> Result<(Vec<RoomRecord>, Messages<'_>), Error> {
    let mut rooms = IndexMap::new();
    let mut messages = Messages::new();
    for line in journal.standing() {
        let room = line
            .room()
            .ok_or(Error::Limit("Journal entry has no room identity"))?;
        match line.kind {
            Kind::Room => {
                let value = field(&line.value, "data")
                    .ok_or(Error::Limit("Journal entry has no room data"))?;
                rooms.insert(room.to_vec(), room_record(value)?);
            }
            Kind::Deleted => {
                rooms.shift_remove(room);
            }
            Kind::Message | Kind::Other => remember_line(&mut messages, line)?,
            Kind::Void => {}
        }
    }
    Ok((rooms.into_values().collect(), messages))
}

fn remember_line<'a>(
    all: &mut Messages<'a>,
    line: &'a crate::chat_journal::Record,
) -> Result<(), Error> {
    let room = line
        .room()
        .ok_or(Error::Limit("Journal entry has no room identity"))?;
    let value = line
        .message()
        .ok_or(Error::Limit("Journal entry has no message data"))?;
    remember(all, room, value)
}

fn remember<'a>(all: &mut Messages<'a>, room: &[u16], message: &'a Value) -> Result<(), Error> {
    let id = identifier(message, "Journal message has no identity")?;
    all.entry(room.to_vec())
        .or_default()
        .insert(id.to_vec(), message);
    Ok(())
}

fn room_record(value: &Value) -> Result<RoomRecord, Error> {
    Ok(RoomRecord {
        id: String::from_utf16_lossy(identifier(value, "Chat room has no identity")?),
        data: canonical(value),
    })
}

fn canonical(value: &Value) -> String {
    let mut output = String::new();
    js_json::stringify(value, &mut output);
    output
}

fn identifier<'a>(value: &'a Value, invalid: &'static str) -> Result<&'a [u16], Error> {
    units(field(value, "id")).ok_or(Error::Limit(invalid))
}

fn text(value: Option<&Value>) -> Result<String, Error> {
    match value {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(units)) => Ok(String::from_utf16_lossy(units)),
        _ => Err(Error::Limit("Chat index text is not a string")),
    }
}

fn message_record(room: &str, value: &Value) -> Result<MessageRecord, Error> {
    let at = number(field(value, "at"))
        .filter(|at| at.is_finite())
        .ok_or(Error::Limit("Journal message has no finite timestamp"))?;
    let index = if truthy(field(value, "deleted")) {
        None
    } else {
        Some(IndexText {
            text: text(field(value, "text"))?,
            sender: text(field(value, "from").and_then(|from| field(from, "name")))?,
        })
    };
    Ok(MessageRecord {
        room_id: room.to_owned(),
        id: String::from_utf16_lossy(identifier(value, "Journal message has no identity")?),
        at,
        data: canonical(value),
        index,
    })
}

fn refuse_existing(destination: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(destination) {
        Ok(_) => Err(Error::Refused(format!(
            "{} already exists",
            destination.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn seed(
    destination: &Path,
    rooms: Vec<RoomRecord>,
    messages: &Messages<'_>,
    journal: &Journal,
) -> Result<Store, Error> {
    let mut records = Vec::new();
    for (room, by_id) in messages {
        let room = String::from_utf16_lossy(room);
        let mut rows = by_id
            .values()
            .map(|message| message_record(&room, message))
            .collect::<Result<Vec<_>, _>>()?;
        rows.sort_by(|a, b| time_order(a.at, b.at));
        records.extend(rows);
    }
    create_private(destination)?;
    let mut db = Store::initialize(destination)?;
    let batch = Batch {
        rooms,
        messages: records,
        deleted_rooms: vec![],
        txn: None,
    };
    // The next restart must recognize the transactions used to build this
    // database. Rows and archive receipts publish in the same SQLite commit.
    db.write(&batch, WriteMode::Seed, &journal.receipts())?;
    Ok(db)
}
