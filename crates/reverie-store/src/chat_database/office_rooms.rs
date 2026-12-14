//! Ordinary human-facing channels from one read-only snapshot of the installed database.
mod history;
use super::{Error, Source, check_version};
pub use history::{History, Member, Message, history};
use reverie_contracts::js_json::{self, Value};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use std::{collections::HashSet, fs, io, path::Path};

const MAX_ROW_BYTES: i64 = 1024 * 1024;
const MAX_CATALOG_BYTES: usize = 64 * 1024 * 1024;

#[derive(Serialize)]
pub struct Room {
    pub id: String,
    pub name: Box<RawValue>,
    pub topic: Box<RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    id: String,
    name: Box<RawValue>,
    topic: Option<Box<RawValue>>,
    created_at: f64,
    archived_at: Option<f64>,
    kind: Option<String>,
    #[serde(default, deserialize_with = "present")]
    owner: bool,
}

fn present<'de, D: serde::Deserializer<'de>>(de: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(de).map(|_| true)
}

pub fn list(root: &Path) -> Result<Vec<Room>, Error> {
    read_catalog(root, Vec::new(), read_rooms)
}

pub fn all_current(root: &Path, ids: &HashSet<String>) -> Result<bool, Error> {
    Ok(selected(root, ids)?.len() == ids.len())
}

/// Read only rooms named in a bounded grant list. Unrelated room rows are never opened.
pub fn selected(root: &Path, ids: &HashSet<String>) -> Result<Vec<Room>, Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if ids.len() > 50 {
        return Err(Error::Limit(
            "Office room grants are limited to fifty rooms",
        ));
    }
    read_catalog(root, Vec::new(), |db| read_selected(db, ids))
}

fn read_catalog<T>(
    root: &Path,
    empty: T,
    read: impl FnOnce(&Connection) -> Result<T, Error>,
) -> Result<T, Error> {
    let path = root.join("chat.db");
    match fs::symlink_metadata(&path) {
        Ok(file) if file.is_file() => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return before_import(root).map(|()| empty);
        }
        _ => return Err(Error::Replaced),
    }
    let source = Source::select(&path)?;
    if source.path != path {
        return Err(Error::Replaced);
    }
    source.read_snapshot(|snapshot| {
        let db = snapshot.connection();
        check_version(db, &path)?;
        read(db)
    })
}

fn before_import(root: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(root.join("chatrooms.json")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err(Error::Refused(
            "The Office chat database has not been imported".into(),
        )),
    }
}

fn read_selected(db: &Connection, ids: &HashSet<String>) -> Result<Vec<Room>, Error> {
    let rows = ids
        .iter()
        .map(|id| named(db, id))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(order_rooms(rows.into_iter().flatten().collect()))
}

fn named(db: &Connection, id: &str) -> Result<Option<(f64, i64, Room)>, Error> {
    let Some((sequence, raw)) = named_record(db, id)? else {
        return Ok(None);
    };
    Ok(project(id, &raw)?.map(|(created, room)| (created, sequence, room)))
}

fn named_record(db: &Connection, id: &str) -> Result<Option<(i64, String)>, Error> {
    let raw: Option<(i64, Option<String>)> = db.prepare_cached(
        "SELECT rowid, CASE WHEN length(CAST(data AS BLOB)) <= ?1 THEN data END FROM rooms WHERE id = ?2",
    )?.query_row(params![MAX_ROW_BYTES, id], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
    let Some((sequence, raw)) = raw else {
        return Ok(None);
    };
    let raw = raw.ok_or(Error::Limit("Office chat room metadata is too large"))?;
    Ok(Some((sequence, raw)))
}

pub enum Visibility {
    Missing,
    Ordinary,
    Unlisted,
}

pub fn visibility(root: &Path, id: &str) -> Result<Visibility, Error> {
    read_catalog(root, Visibility::Missing, |db| {
        match named_record(db, id)? {
            Some((_, data)) if project(id, &data)?.is_some() => Ok(Visibility::Ordinary),
            Some(_) => Ok(Visibility::Unlisted),
            None => Ok(Visibility::Missing),
        }
    })
}

fn read_rooms(db: &Connection) -> Result<Vec<Room>, Error> {
    // The BLOB length and CASE keep oversized rows out of the Rust process.
    let mut statement = db.prepare(
        "SELECT id, rowid, CASE WHEN length(CAST(data AS BLOB)) <= ?1 THEN data END FROM rooms",
    )?;
    let mut rows = statement.query([MAX_ROW_BYTES])?;
    let mut total = 0;
    let mut rooms = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let sequence = row.get(1)?;
        let raw: Option<String> = row.get(2)?;
        let raw = raw.ok_or(Error::Limit("Office chat room metadata is too large"))?;
        total += raw.len();
        if total > MAX_CATALOG_BYTES {
            return Err(Error::Limit("Office chat room catalog is too large"));
        }
        if let Some((created, room)) = project(&id, &raw)? {
            rooms.push((created, sequence, room));
        }
    }
    Ok(order_rooms(rooms))
}

fn order_rooms(mut rooms: Vec<(f64, i64, Room)>) -> Vec<Room> {
    rooms.sort_by(|(left, first, _), (right, second, _)| {
        left.total_cmp(right).then(first.cmp(second))
    });
    rooms.into_iter().map(|(_, _, room)| room).collect()
}

fn project(id: &str, raw: &str) -> Result<Option<(f64, Room)>, Error> {
    let record: Record = serde_json::from_str(raw)?;
    if record.id != id {
        return Err(Error::Refused(
            "Office chat room key does not match its metadata".into(),
        ));
    }
    if record.kind.is_some() || record.owner || record.archived_at.is_some_and(|at| at != 0.0) {
        return Ok(None);
    }
    let topic = record.topic.map_or_else(|| to_raw_value(""), Ok)?;
    if ![&record.name, &topic]
        .iter()
        .all(|raw| matches!(js_json::parse(raw.get(), 1), Ok(Value::String(_))))
    {
        return Err(Error::Refused("Invalid Office chat room text".into()));
    }
    Ok(Some((
        record.created_at,
        Room {
            id: record.id,
            name: record.name,
            topic,
        },
    )))
}
