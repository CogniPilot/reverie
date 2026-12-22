//! A visibility change is audited and announced in the room it changes.
use super::super::{Draft, Prepared, compose_message, compose_room, latest_message};
use super::{Error, Planned, StoredRoom, direct, encode, operation, text};
use crate::{chat_audit, chat_database::MessageRecord};
use reverie_contracts::js_json::{Object, Value};
use rusqlite::Connection;
use std::path::Path;

const AUDIT: &str = "chatrooms.json.audit.jsonl";

/// What must still hold, and be recorded, when the announced change commits.
pub(super) struct Announcement {
    room: String,
    latest: Option<(String, f64)>,
    audit: String,
}

impl Announcement {
    /// Confirm the announcement is still the room's newest line, then append the audit record.
    pub(super) fn confirm(&self, db: &Connection, root: &Path) -> Result<bool, Error> {
        if latest_message(db, &self.room)? != self.latest {
            return Ok(false);
        }
        chat_audit::append(&root.join(AUDIT), &self.audit)?;
        Ok(true)
    }
}

fn label(public: bool) -> &'static str {
    if public { "public" } else { "private" }
}

pub(super) fn plan<'a>(
    db: &Connection,
    stored: &'a StoredRoom,
    public: bool,
    by: &[u16],
    at: i64,
) -> Result<Planned<'a>, Error> {
    let room = &stored.record;
    let was = !direct(room) && room.get("visibility") == Some(&text("public"));
    let mut command = operation("visibility");
    command.set("public", Value::Bool(public));
    let mut planned = stored.set(command)?;
    if let Planned::Revision(revision) = &mut planned
        && was != public
    {
        let latest = latest_message(db, &stored.id)?;
        let message = announce(stored, latest.as_ref(), public, at)?;
        let mut audit = Object::default();
        audit.set("at", Value::Number(at as f64));
        audit.set("action", text("visibility"));
        audit.set("roomId", text(&stored.id));
        audit.set("by", Value::String(by.to_vec()));
        audit.set("byKind", text("user"));
        audit.set("from", text(label(was)));
        audit.set("to", text(label(public)));
        revision.announcement = Some((
            message,
            Announcement {
                room: stored.id.clone(),
                latest,
                audit: encode(&Value::Object(audit)),
            },
        ));
    }
    Ok(planned)
}

/// The room line the console posts for an owner's change. It is shown, never delivered.
fn announce(
    stored: &StoredRoom,
    latest: Option<&(String, f64)>,
    public: bool,
    at: i64,
) -> Result<MessageRecord, Error> {
    let members: Vec<String> = match stored.record.get("members") {
        Some(Value::Array(members)) => members
            .iter()
            .filter_map(|member| match member {
                Value::Object(member) => match member.get("sessionId") {
                    Some(Value::String(id)) => Some(String::from_utf16_lossy(id)),
                    _ => None,
                },
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut sender = Object::default();
    sender.set("kind", text("system"));
    sender.set("name", text("system"));
    let words = format!("The owner made this channel {}", label(public));
    let draft = Draft {
        text: words.encode_utf16().collect(),
        to: None,
        reply_to: None,
        poll: None,
        attachments: Vec::new(),
        attached: Vec::new(),
    };
    let room = compose_room(&stored.id, &members, None, latest);
    let (wire, body) = draft.plan(room, sender, &[], at)?;
    let Prepared::Message(message) = compose_message(&wire, &body, |_| Ok(None))? else {
        return Err(Error::Refused("Invalid channel announcement".into()));
    };
    message
        .batch(&stored.id)?
        .messages
        .pop()
        .ok_or_else(|| Error::Refused("Invalid channel announcement".into()))
}
