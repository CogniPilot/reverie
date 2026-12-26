//! Channel settings change the stored room record through the chat journal.
mod directory;
mod read;
mod seat;
mod visibility;

use super::{
    Batch, Error, JournalOutcome, LiveChat, Mutation, Store, encode, named_record, parse, text,
};
use crate::chat_database::{MessageRecord, RoomRecord};
pub use directory::RoomsOrdered;
use reverie_contracts::{
    chat_room,
    js_json::{Object, Value},
};
use rusqlite::Connection;
use serde_json::value::RawValue;
use std::path::Path;
use visibility::Announcement;

/// A change the installed console applies with one room command.
/// How a room wakes its members.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomWake {
    All,
    Mentions,
    /// Remove the room's own choice.
    Default,
}

impl RoomWake {
    fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Mentions => "mentions",
            Self::Default => "default",
        }
    }
}

pub enum RoomChange {
    Edit {
        name: Option<String>,
        topic: Option<String>,
    },
    Place {
        workspace: Option<String>,
        category: Option<String>,
    },
    Archive(bool),
    /// Wake members for every message, only for mentions, or as the office default.
    Wake(RoomWake),
    /// Make a channel public or private. `by` is the owner's name for the audit record.
    Visibility {
        public: bool,
        by: Vec<u16>,
    },
    /// Wake one member for everything the room wakes, or only for what is meant for it.
    Notify {
        member: String,
        mentions: bool,
    },
    /// Move the owner's read cursor to a time, or to the newest message.
    Read {
        at: Option<f64>,
    },
}

pub enum RoomManaged {
    /// The reply data: the committed settings under the field names of the console's
    /// room view, the changed member record, or the read cursor with what is left unread.
    Saved(Box<RawValue>),
    Missing,
    Refused {
        code: String,
        message: String,
    },
    Changed,
    Held,
}

impl LiveChat {
    pub fn change_room<G>(
        &mut self,
        id: &str,
        change: &RoomChange,
        at: i64,
        admit: impl FnOnce(&Path) -> Option<G>,
        current: impl FnOnce(&Path, &G) -> bool,
    ) -> Result<RoomManaged, Error> {
        let Some(mut database) = self.open()? else {
            return Ok(RoomManaged::Missing);
        };
        let Some(stored) = StoredRoom::read(&database.db, id)? else {
            return Ok(RoomManaged::Missing);
        };
        let planned = match change {
            RoomChange::Edit { name, topic } => {
                stored.set(texts("edit", [("name", name), ("topic", topic)]))?
            }
            RoomChange::Place {
                workspace,
                category,
            } => {
                let fields = [("workspace", workspace), ("category", category)];
                stored.set(texts("place", fields))?
            }
            RoomChange::Archive(archived) => {
                let mut command = operation("archive");
                command.set("archived", Value::Bool(*archived));
                command.set("now", Value::Number(at as f64));
                stored.set(command)?
            }
            RoomChange::Wake(wake) => {
                let mut command = operation("wake");
                command.set("mode", text(wake.as_str()));
                stored.set(command)?
            }
            RoomChange::Visibility { public, by } => {
                visibility::plan(&database.db, &stored, *public, by, at)?
            }
            RoomChange::Notify { member, mentions } => seat::notify(&stored, member, *mentions)?,
            RoomChange::Read { at } => read::plan(&database.db, &self.root, &stored, *at)?,
        };
        match planned {
            Planned::Revision(revision) => {
                self.publish_room(&mut database, *revision, at, admit, current)
            }
            Planned::Refused(refusal) => Ok(refusal),
        }
    }

    /// Commit one changed room record, or confirm the authority of a change that alters nothing.
    fn publish_room<G>(
        &mut self,
        database: &mut Store,
        revision: Revision<'_>,
        at: i64,
        admit: impl FnOnce(&Path) -> Option<G>,
        current: impl FnOnce(&Path, &G) -> bool,
    ) -> Result<RoomManaged, Error> {
        let Revision {
            stored,
            record,
            reply,
            announcement,
        } = revision;
        let name = match record.get("name") {
            Some(Value::String(name)) => name.clone(),
            _ => Vec::new(),
        };
        let data = encode(&Value::Object(record));
        if data == stored.raw && announcement.is_none() {
            // The journaled path refuses a failed admission the same way.
            let authority = admit(&self.root).ok_or_else(authority_changed)?;
            let unchanged = database.history_current()
                && stored.still_current(&database.db)?
                && current(&self.root, &authority);
            return Ok(if unchanged {
                RoomManaged::Saved(reply)
            } else {
                RoomManaged::Changed
            });
        }
        let (messages, announcement) = match announcement {
            Some((message, announcement)) => (vec![message], Some(announcement)),
            None => (vec![], None),
        };
        let batch = Batch {
            rooms: vec![RoomRecord {
                id: stored.id.clone(),
                data,
            }],
            messages,
            deleted_rooms: vec![],
            txn: None,
        };
        let outcome = self.commit_mutation(
            database,
            Mutation {
                id: &stored.id,
                name: &name,
                batch: &batch,
                at,
                deliveries: &[],
            },
            admit,
            |db, root, authority| {
                if !(stored.still_current(db)? && current(root, authority)) {
                    return Ok(false);
                }
                // The audit record is written last, once nothing else can refuse the change.
                announcement
                    .as_ref()
                    .map_or(Ok(true), |announcement| announcement.confirm(db, root))
            },
        )?;
        Ok(match outcome {
            JournalOutcome::Committed => RoomManaged::Saved(reply),
            JournalOutcome::Rejected { .. } => RoomManaged::Changed,
            JournalOutcome::Held { .. } => RoomManaged::Held,
        })
    }
}

fn authority_changed() -> Error {
    Error::Refused("Chat authority changed".into())
}

enum Planned<'a> {
    Revision(Box<Revision<'a>>),
    Refused(RoomManaged),
}

/// The next record of a room, the reply that reports it and a room line announcing it.
struct Revision<'a> {
    stored: &'a StoredRoom,
    record: Object,
    reply: Box<RawValue>,
    announcement: Option<(MessageRecord, Announcement)>,
}

/// The committed record a change was planned on. A commit requires the same bytes.
pub(in crate::chat_database::office_rooms) struct StoredRoom {
    pub(in crate::chat_database::office_rooms) id: String,
    pub(in crate::chat_database::office_rooms) raw: String,
    pub(in crate::chat_database::office_rooms) record: Object,
}

impl StoredRoom {
    pub(in crate::chat_database::office_rooms) fn read(
        db: &Connection,
        id: &str,
    ) -> Result<Option<Self>, Error> {
        let Some((_, raw)) = named_record(db, id)? else {
            return Ok(None);
        };
        Self::decode(id, raw)
    }

    /// Decode a committed record read under its key.
    pub(in crate::chat_database::office_rooms) fn decode(
        id: &str,
        raw: String,
    ) -> Result<Option<Self>, Error> {
        let Value::Object(record) = parse(&raw)? else {
            return Err(Error::Refused("Invalid chat room metadata".into()));
        };
        if record.get("id") != Some(&text(id)) {
            return Err(Error::Refused(
                "Office chat room key does not match its metadata".into(),
            ));
        }
        // Another console owner's room is outside this Office, as it is for the room reads.
        if record.get("owner").is_some() {
            return Ok(None);
        }
        Ok(Some(Self {
            id: id.to_owned(),
            raw,
            record,
        }))
    }

    fn still_current(&self, db: &Connection) -> Result<bool, Error> {
        Ok(named_record(db, &self.id)?.is_some_and(|(_, raw)| raw == self.raw))
    }
}

impl StoredRoom {
    /// Plan a settings command of the installed console on this record.
    fn set(&self, mut command: Object) -> Result<Planned<'_>, Error> {
        command.set(
            "room",
            Value::Object(selected(
                &self.record,
                &["kind", "dm", "userReadAt", "archivedAt"],
            )),
        );
        let patch = match decide(command)? {
            Decision::Value(Value::Object(patch)) => patch,
            Decision::Value(_) => return Err(invalid_decision()),
            Decision::Refused(refusal) => return Ok(Planned::Refused(refusal)),
        };
        let mut record = self.record.clone();
        apply_fields(&mut record, patch);
        Ok(Planned::Revision(Box::new(Revision {
            stored: self,
            reply: settings_view(&record)?,
            record,
            announcement: None,
        })))
    }
}

fn operation(name: &str) -> Object {
    let mut command = Object::default();
    command.set("op", text(name));
    command
}

/// A command whose optional text fields are sent only when the request gave them.
fn texts(name: &str, fields: [(&str, &Option<String>); 2]) -> Object {
    let mut command = operation(name);
    for (key, value) in fields {
        if let Some(value) = value {
            command.set(key, text(value));
        }
    }
    command
}

fn selected(room: &Object, keys: &[&str]) -> Object {
    let mut fields = Object::default();
    for key in keys {
        if let Some(value) = room.get(key) {
            fields.set(key, value.clone());
        }
    }
    fields
}

enum Decision {
    Value(Value),
    Refused(RoomManaged),
}

fn decide(command: Object) -> Result<Decision, Error> {
    let response = chat_room::execute(&encode(&Value::Object(command)))
        .map_err(|error| Error::Refused(error.to_string()))?;
    let Value::Object(mut response) = parse(&response)? else {
        return Err(invalid_decision());
    };
    if let Some(value) = response.remove_named("value") {
        return Ok(Decision::Value(value));
    }
    match (response.get("code"), response.get("error")) {
        (Some(Value::String(code)), Some(Value::String(message))) => {
            Ok(Decision::Refused(RoomManaged::Refused {
                code: String::from_utf16_lossy(code),
                message: String::from_utf16_lossy(message),
            }))
        }
        _ => Err(invalid_decision()),
    }
}

fn invalid_decision() -> Error {
    Error::Refused("Invalid chat room decision".into())
}

/// Set each field in place, or after the existing ones. A null removes its field.
fn apply_fields(record: &mut Object, patch: Object) {
    for (key, value) in patch.into_entries() {
        if value == Value::Null {
            record.remove(&key);
        } else {
            record.insert(key, value);
        }
    }
}

pub(in crate::chat_database::office_rooms) fn direct(room: &Object) -> bool {
    room.get("kind") == Some(&text("dm"))
        && matches!(room.get("dm"), Some(Value::Array(peers)) if peers.len() >= 2)
}

fn coordinator(room: &Object) -> Option<&Value> {
    let Some(Value::Array(members)) = room.get("members") else {
        return None;
    };
    members.iter().find_map(|member| match member {
        Value::Object(member) if member.get("role") == Some(&text("coordinator")) => {
            member.get("sessionId")
        }
        _ => None,
    })
}

/// The stored settings of the console's room view. Live member state and message
/// counts are observations of a running console and are left to the room reads.
fn settings_view(room: &Object) -> Result<Box<RawValue>, Error> {
    let mut view = room_identity(room);
    room_settings(&mut view, room);
    Ok(RawValue::from_string(encode(&Value::Object(view)))?)
}

/// The fields that open the console's room view.
pub(in crate::chat_database::office_rooms) fn room_identity(room: &Object) -> Object {
    let mut view = selected(room, &["id", "name", "createdAt"]);
    if let Some(session) = coordinator(room) {
        view.set("coordinatorId", session.clone());
    }
    view
}

/// The stored settings that close the console's room view, after its members and messages.
pub(in crate::chat_database::office_rooms) fn room_settings(view: &mut Object, room: &Object) {
    for (key, value) in selected(
        room,
        &["workspace", "category", "topic", "archivedAt", "wake"],
    )
    .into_entries()
    {
        view.insert(key, value);
    }
    let direct = direct(room);
    let public = !direct && room.get("visibility") == Some(&text("public"));
    view.set(
        "visibility",
        text(if public { "public" } else { "private" }),
    );
    for key in ["position", "kind"] {
        if let Some(value) = room.get(key) {
            view.set(key, value.clone());
        }
    }
    if let Some(peers) = room.get("dm").filter(|_| direct) {
        view.set("dm", peers.clone());
    }
    let read_at = room.get("userReadAt").cloned();
    view.set("userReadAt", read_at.unwrap_or(Value::Number(0.0)));
}
