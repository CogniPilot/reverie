//! Board observations from the same recent chat window used by the installed console.
use super::{Error, MAX_CATALOG_BYTES, MAX_ROW_BYTES, named_record, read_catalog};
use reverie_contracts::{
    board_attention::RoomObservation,
    board_state::notes::{PollOptions, Target},
};
use reverie_core::chat_window::MAX_MESSAGES_PER_ROOM;
use rusqlite::{Connection, OptionalExtension, Statement, params};
use std::path::Path;

pub(crate) fn board_rooms(root: &Path, pins: bool) -> Result<Vec<RoomObservation>, Error> {
    read_catalog(root, Vec::new(), |db| read(db, pins))
}

/// Whether the owner made `session` a coordinator of a live room.
pub(crate) fn board_coordinator(root: &Path, session: &str) -> Result<bool, Error> {
    read_catalog(root, false, |db| {
        let mut rooms = db.prepare(
            "SELECT id, CASE WHEN length(CAST(data AS BLOB)) <= ?1 THEN data END FROM rooms",
        )?;
        let mut rows = rooms.query([MAX_ROW_BYTES])?;
        let mut budget = MAX_CATALOG_BYTES;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let metadata = bounded(row.get(1)?, &mut budget)?;
            let room = RoomObservation::from_committed(&id, &metadata)
                .map_err(|error| Error::Refused(error.message))?;
            if room.coordinates(session) {
                return Ok(true);
            }
        }
        Ok(false)
    })
}

/// A live room's seats and, when its message still carries one, the poll's options.
pub(crate) struct PollRoom {
    pub(crate) members: Vec<String>,
    pub(crate) poll: Option<PollOptions>,
}

pub(crate) fn board_poll(root: &Path, target: &Target) -> Result<Option<PollRoom>, Error> {
    let Target::Poll { room, message } = target else {
        return Ok(None);
    };
    read_catalog(root, None, |db| {
        let Some((_, metadata)) = named_record(db, room)? else {
            return Ok(None);
        };
        let metadata = RoomObservation::from_committed(room, &metadata)
            .map_err(|error| Error::Refused(error.message))?;
        if !metadata.active() {
            return Ok(None);
        }
        let row: Option<Option<String>> = db
            .prepare_cached(
                "SELECT CASE WHEN length(CAST(m.data AS BLOB)) <= ?3 THEN m.data END
                 FROM messages AS m WHERE m.room_id = ?1 AND m.id = ?2
                 AND NOT EXISTS (SELECT 1 FROM messages AS newer
                   WHERE newer.room_id = m.room_id AND (newer.at, newer.id) > (m.at, m.id)
                   LIMIT 1 OFFSET ?4)",
            )?
            .query_row(
                params![room, message, MAX_ROW_BYTES, MAX_MESSAGES_PER_ROOM - 1],
                |row| row.get(0),
            )
            .optional()?;
        let poll = match row {
            None => None,
            Some(Some(row)) => PollOptions::from_message(target, &row)
                .map_err(|error| Error::Refused(error.message))?,
            Some(None) => return Err(Error::Limit("Board chat observation row is too large")),
        };
        Ok(Some(PollRoom {
            members: metadata.member_sessions(),
            poll,
        }))
    })
}

fn read(db: &Connection, pins: bool) -> Result<Vec<RoomObservation>, Error> {
    let mut rooms = db.prepare(
        "SELECT id, CASE WHEN length(CAST(data AS BLOB)) <= ?1 THEN data END AS metadata
         FROM rooms ORDER BY coalesce(json_extract(metadata, '$.createdAt'), 0), rowid",
    )?;
    // Apply the window limit before filtering poll rows. An older archived poll
    // must stay off the Board even if it was never explicitly closed.
    let mut observations = db.prepare(
        "SELECT CASE WHEN length(CAST(data AS BLOB)) <= ?3 THEN data END
         FROM (SELECT data, at, id FROM messages
               WHERE room_id = ?1 ORDER BY at DESC, id DESC LIMIT ?2)
         WHERE json_type(data, '$.poll') IS NOT NULL
            OR (?4 AND json_type(data, '$.pinned') IS NOT NULL)
         ORDER BY at, id",
    )?;
    let mut rows = rooms.query([MAX_ROW_BYTES])?;
    let mut result = Vec::new();
    let mut budget = MAX_CATALOG_BYTES;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let metadata = bounded(row.get(1)?, &mut budget)?;
        let mut room = RoomObservation::from_committed(&id, &metadata)
            .map_err(|error| Error::Refused(error.message))?;
        if !room.active() {
            continue;
        }
        room.observe_committed_messages(&messages(&mut observations, &id, pins, &mut budget)?)
            .map_err(|error| Error::Refused(error.message))?;
        result.push(room);
    }
    Ok(result)
}

fn messages(
    statement: &mut Statement<'_>,
    room: &str,
    pins: bool,
    budget: &mut usize,
) -> Result<Vec<String>, Error> {
    let mut rows = statement.query(params![room, MAX_MESSAGES_PER_ROOM, MAX_ROW_BYTES, pins])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        result.push(bounded(row.get(0)?, budget)?);
    }
    Ok(result)
}

fn bounded(value: Option<String>, budget: &mut usize) -> Result<String, Error> {
    let value = value.ok_or(Error::Limit("Board chat observation row is too large"))?;
    *budget = budget
        .checked_sub(value.len())
        .ok_or(Error::Limit("Board chat observations are too large"))?;
    Ok(value)
}
