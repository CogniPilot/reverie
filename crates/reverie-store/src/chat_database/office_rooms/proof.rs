//! Keep selected chat messages and membership current until the HTTP response.
use super::{Error, MAX_ROW_BYTES, RulesObservation, named_record, read_catalog};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Default)]
pub(crate) struct ChatProof {
    rooms: Vec<(String, [u8; 32])>,
    messages: Vec<(String, String, [u8; 32])>,
    rules: Option<RulesObservation>,
}

pub(super) fn revision(raw: &str) -> [u8; 32] {
    Sha256::digest(raw.as_bytes()).into()
}

impl ChatProof {
    pub(super) fn room(&mut self, id: &str, raw: &str) {
        self.rooms.push((id.to_owned(), revision(raw)));
    }

    pub(super) fn message(&mut self, room: &str, id: &str, digest: [u8; 32]) {
        self.messages.push((room.to_owned(), id.to_owned(), digest));
    }

    pub(crate) fn rules(&mut self, rules: RulesObservation) {
        self.rules = Some(rules);
    }

    pub(crate) fn current(&self, root: &Path) -> bool {
        if self.rooms.is_empty() && self.rules.is_none() {
            return true;
        }
        read_catalog(root, false, |db| self.verify(db)).unwrap_or(false)
            && self.rules.as_ref().is_none_or(|rules| rules.enabled(root))
    }

    pub(super) fn verify(&self, db: &Connection) -> Result<bool, Error> {
        for (id, digest) in &self.rooms {
            if named_record(db, id)?.is_none_or(|(_, raw)| revision(&raw) != *digest) {
                return Ok(false);
            }
        }
        for (room, id, digest) in &self.messages {
            if selected_message(db, room, id)?.is_none_or(|raw| revision(&raw) != *digest) {
                return Ok(false);
            }
        }
        match &self.rules {
            Some(rules) => rules.matches(db),
            None => Ok(true),
        }
    }
}

pub(super) fn selected_message(
    db: &Connection,
    room: &str,
    id: &str,
) -> Result<Option<String>, Error> {
    let raw: Option<Option<String>> = db
        .prepare_cached("SELECT CASE WHEN length(CAST(data AS BLOB)) <= ?3 THEN data END FROM messages WHERE room_id = ?1 AND id = ?2")?
        .query_row(params![room, id, MAX_ROW_BYTES], |row| row.get(0))
        .optional()?;
    Ok(raw.flatten())
}
