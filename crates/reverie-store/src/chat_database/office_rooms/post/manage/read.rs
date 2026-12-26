//! The owner's read cursor moves forward to a message the room holds.
use super::{Error, Planned, StoredRoom, operation};
use crate::chat_database::office_rooms::console;
use reverie_contracts::js_json::Value;
use rusqlite::Connection;
use std::path::Path;

/// Plan the cursor at `at`, or at the newest message. The room rules keep it from
/// moving backward or past the newest message, and the reply counts what is left.
pub(super) fn plan<'a>(
    db: &Connection,
    root: &Path,
    stored: &'a StoredRoom,
    at: Option<f64>,
) -> Result<Planned<'a>, Error> {
    let mut command = operation("read");
    if let Some(at) = at {
        command.set("at", Value::Number(at));
    }
    command.set("newest", Value::Number(console::newest(db, stored)?));
    let mut planned = stored.set(command)?;
    if let Planned::Revision(revision) = &mut planned {
        revision.reply = console::read_receipt(db, root, stored, &revision.record)?;
    }
    Ok(planned)
}
