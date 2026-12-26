//! Which uploads a room's stored messages name.
//!
//! The console keeps every upload a message names, including the files a deleted message leaves on its
//! tombstone so a restore finds them, and serves a file unless a deleted message is the only one naming it.
use super::{Audience, Error, MAX_ROW_BYTES, named_record, project, read_catalog};
use crate::chat_journal::{MAX_DEPTH, field, truthy};
use reverie_contracts::js_json::{self, Value};
use rusqlite::{Connection, params};
use std::{collections::HashSet, path::Path};

#[derive(Debug, Default)]
pub struct AttachmentReferences {
    /// Named by any message, deleted or not.
    kept: HashSet<String>,
    /// Named by a message that is not deleted.
    live: HashSet<String>,
    /// Named on the tombstone of a deleted message.
    dead: HashSet<String>,
}

impl AttachmentReferences {
    /// The uploads the sweep of unreferenced files must keep.
    pub fn kept(&self) -> &HashSet<String> {
        &self.kept
    }

    /// Whether the file may be sent: one whose only reference is a deleted message is not, until a
    /// restore. An upload no message names yet is.
    pub fn serves(&self, file: &str) -> bool {
        self.live.contains(file) || !self.dead.contains(file)
    }

    fn observe(&mut self, message: &Value) {
        let deleted = field(message, "deleted");
        let attached = ids(field(message, "attachments"));
        let buried = ids(deleted.and_then(|tombstone| field(tombstone, "attachments")));
        if !truthy(deleted) {
            self.live.extend(attached.iter().cloned());
        }
        self.kept.extend(attached);
        self.kept.extend(buried.iter().cloned());
        self.dead.extend(buried);
    }
}

fn ids(attachments: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(attachments)) = attachments else {
        return Vec::new();
    };
    attachments
        .iter()
        .filter_map(|attachment| match field(attachment, "id") {
            Some(Value::String(id)) => String::from_utf16(id).ok(),
            _ => None,
        })
        .collect()
}

/// The room's attachment references, or none when the room is not there for this audience.
pub fn attachment_references(
    root: &Path,
    id: &str,
    audience: Audience,
) -> Result<Option<AttachmentReferences>, Error> {
    read_catalog(root, None, |db| {
        if !present(db, id, audience)? {
            return Ok(None);
        }
        let mut references = AttachmentReferences::default();
        // Most messages carry no files; only the ones that mention attachments are decoded.
        let mut statement = db.prepare_cached(
            "SELECT CASE WHEN length(CAST(data AS BLOB)) <= ?1 THEN data END
             FROM messages WHERE room_id = ?2 AND instr(data, '\"attachments\"') > 0",
        )?;
        let mut rows = statement.query(params![MAX_ROW_BYTES, id])?;
        while let Some(row) = rows.next()? {
            let raw: Option<String> = row.get(0)?;
            let raw = raw.ok_or(Error::Limit("Office message metadata is too large"))?;
            let message = js_json::parse(&raw, MAX_DEPTH)
                .map_err(|_| Error::Refused("Invalid Office message".into()))?;
            references.observe(&message);
        }
        Ok(Some(references))
    })
}

/// Whether the room is there for this audience: a live channel, or the primary owner's own direct message.
pub fn room_present(root: &Path, id: &str, audience: Audience) -> Result<bool, Error> {
    read_catalog(root, false, |db| present(db, id, audience))
}

fn present(db: &Connection, id: &str, audience: Audience) -> Result<bool, Error> {
    let Some((_, data)) = named_record(db, id)? else {
        return Ok(false);
    };
    Ok(project(id, &data, audience)?.is_some())
}
