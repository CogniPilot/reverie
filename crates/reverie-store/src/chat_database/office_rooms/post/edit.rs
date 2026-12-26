//! The primary owner edits, deletes or restores a committed message.
//!
//! The original goes to the audit log first (`chat_audit::mutate`, the same transition the paired console
//! uses), then the new version replaces the stored row through the journaled writer. A deletion keeps a
//! tombstone, and pending deliveries of a deleted message stop being offered (`committed_deliveries`).
//! Members an edited original was delivered to are queued the edited message again, so an agent does not
//! go on acting on the old text.
use super::super::hook_notes;
use super::{
    Audience, Batch, Error, JournalOutcome, LiveChat, Message, Mutation, RoomSnapshot, delivery,
    encode, message_with_data, parse,
};
use crate::chat_audit;
use reverie_contracts::js_json::{Object, Value};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::value::RawValue;
use std::path::Path;

pub(super) const AUDIT_FILE: &str = "chatrooms.json.audit.jsonl";

pub enum Edit {
    /// The new version, committed.
    Saved(Box<RawValue>),
    /// The text was already the message's text; nothing was written.
    Unchanged(Box<RawValue>),
    Missing,
    /// The message cannot take this edit: `code` is the console's error code, `error` its message.
    Rejected {
        code: String,
        error: String,
    },
    /// The room or the writer's authority changed before the commit.
    Refused,
    Held,
}

/// One message change: whose message, what happens to it, and who is recorded as making it.
pub struct EditRequest<'a> {
    pub room: &'a str,
    pub message: &'a str,
    pub change: Change<'a>,
    pub by: &'a str,
    pub at: i64,
}

#[derive(Clone, Copy)]
pub enum Change<'a> {
    /// Replace the text of the owner's own message.
    Edit { text: &'a str },
    /// Soft delete, recording the deleter's rank (the console's owner rank is 100).
    Delete { rank: f64 },
    /// Bring a deleted message back from the audit log.
    Restore,
    /// Pin or unpin a channel message as the owner.
    Pin { on: bool },
    /// Close a poll as the owner. The agent that asked it is told the results in its hook queue.
    ClosePoll,
    /// Set, clear or toggle the owner's reaction. Reactions are not audited, as in the console.
    React { emoji: &'a str, on: Option<bool> },
    /// Vote, change or withdraw the owner's vote on an open poll. Votes are not audited, as in the console.
    /// The agent that asked the poll is told where the vote settled, once.
    Vote { options: &'a [String] },
}

/// What the room says about a pin, read with the message.
struct PinContext {
    direct: bool,
    count: usize,
}

impl LiveChat {
    pub fn change_message<G>(
        &mut self,
        request: &EditRequest<'_>,
        admit: impl FnOnce(&Path) -> Option<G>,
        current: impl FnOnce(&Path, &G) -> bool,
    ) -> Result<Edit, Error> {
        let Some(mut database) = self.open()? else {
            return Ok(Edit::Missing);
        };
        let Some(room) =
            RoomSnapshot::read(&database.db, request.room, None, Audience::PrimaryOwner)?
        else {
            return Ok(Edit::Missing);
        };
        let Some(stored) = stored_message(&database.db, request.room, request.message, room.after)?
        else {
            return Ok(Edit::Missing);
        };
        let audit = self.root.join(AUDIT_FILE);
        let pins = PinContext {
            direct: room.participants.is_some(),
            count: pinned_count(&database.db, request.room)?,
        };
        let edited = match transition(&audit, &stored, request, &pins)? {
            Transition::Changed(edited) => edited,
            Transition::Unchanged => return Ok(Edit::Unchanged(RawValue::from_string(stored)?)),
            Transition::Rejected { code, error } => return Ok(Edit::Rejected { code, error }),
        };
        let deliveries = match request.change {
            Change::Edit { .. } => informed(&self.root, &room.data, &stored, request.at)?,
            Change::Pin { on: true } => everyone(&room.data, request.message, request.at)?,
            Change::Delete { .. }
            | Change::Restore
            | Change::Pin { on: false }
            | Change::ClosePoll
            | Change::React { .. }
            | Change::Vote { .. } => {
                vec![]
            }
        };
        let raw = RawValue::from_string(encode(&edited))?;
        let batch = Batch {
            rooms: vec![],
            messages: vec![message_with_data(
                request.room,
                &edited,
                raw.get().to_owned(),
            )?],
            deleted_rooms: vec![],
            txn: None,
        };
        let outcome = self.commit_mutation(
            &mut database,
            Mutation {
                id: request.room,
                name: &room.name,
                batch: &batch,
                at: request.at,
                deliveries: &deliveries,
            },
            admit,
            |db, root, authority| {
                Ok(room.still_current(db)?
                    && stored_message(db, request.room, request.message, room.after)?.as_ref()
                        == Some(&stored)
                    && current(root, authority))
            },
        )?;
        Ok(match outcome {
            JournalOutcome::Committed => {
                self.note_change(request, &room.data, &stored, &edited);
                Edit::Saved(raw)
            }
            JournalOutcome::Rejected { .. } => Edit::Refused,
            JournalOutcome::Held { .. } => Edit::Held,
        })
    }

    /// Tell the hook queue what a committed change means for the message's author. The change stands
    /// whatever happens here: a queue that cannot be written loses the note, as a restart of the console
    /// lost the ones it kept in memory.
    fn note_change(&self, request: &EditRequest<'_>, room: &str, before: &str, after: &Value) {
        let at = request.at as f64;
        let _ = match request.change {
            Change::Vote { .. } => hook_notes::owner_voted(&self.root, room, before, at),
            Change::ClosePoll => hook_notes::poll_closed(&self.root, room, after, at),
            Change::Delete { .. } => {
                hook_notes::message_deleted(&self.root, request.room, request.message)
            }
            Change::Edit { .. } | Change::Restore | Change::Pin { .. } | Change::React { .. } => {
                Ok(())
            }
        };
    }
}

/// The stored row of a message the owner can still see (after their own cleared history).
pub(super) fn stored_message(
    db: &Connection,
    room: &str,
    message: &str,
    after: f64,
) -> Result<Option<String>, Error> {
    Ok(db
        .prepare_cached("SELECT data FROM messages WHERE room_id = ? AND id = ? AND at > ?")?
        .query_row(params![room, message, after], |row| row.get(0))
        .optional()?)
}

enum Transition {
    Changed(Value),
    Unchanged,
    Rejected { code: String, error: String },
}

/// The message with the owner's reaction applied through the shared interaction rules.
fn react(stored: &str, emoji: &str, on: Option<bool>) -> Result<Transition, Error> {
    let message = parse(stored)?;
    let mut input = Object::default();
    input.set("op", text("react"));
    input.set("message", message.clone());
    input.set("emoji", text(emoji));
    input.set("who", text("user"));
    if let Some(on) = on {
        input.set("on", Value::Bool(on));
    }
    let Value::Object(mut outcome) = interact(input)? else {
        return Err(Error::Refused("Invalid chat reaction".into()));
    };
    let Some(reactions) = outcome.remove_named("value") else {
        return rejected(&outcome);
    };
    let Value::Object(mut next) = message else {
        return Err(Error::Refused("Invalid chat message".into()));
    };
    let before = next.remove_named("reactions").unwrap_or(Value::Null);
    if before == reactions {
        return Ok(Transition::Unchanged);
    }
    if reactions != Value::Null {
        next.set("reactions", reactions);
    }
    Ok(Transition::Changed(Value::Object(next)))
}

/// The message with the owner's vote applied through the shared poll rules.
fn vote(stored: &str, options: &[String], at: i64) -> Result<Transition, Error> {
    let message = parse(stored)?;
    let mut input = Object::default();
    input.set("op", text("vote"));
    input.set("message", message.clone());
    input.set("who", text("user"));
    input.set(
        "tokens",
        Value::Array(options.iter().map(|option| text(option)).collect()),
    );
    input.set("now", Value::Number(at as f64));
    input.set("members", Value::Array(vec![]));
    let Value::Object(mut outcome) = interact(input)? else {
        return Err(Error::Refused("Invalid chat vote".into()));
    };
    let Some(Value::Object(mut result)) = outcome.remove_named("value") else {
        return rejected(&outcome);
    };
    let votes = result.remove_named("votes").unwrap_or(Value::Null);
    let Value::Object(mut next) = message else {
        return Err(Error::Refused("Invalid chat message".into()));
    };
    let Some(Value::Object(poll)) = next.get_mut("poll") else {
        return Err(Error::Refused("Invalid chat poll".into()));
    };
    if poll.get("votes") == Some(&votes) {
        return Ok(Transition::Unchanged);
    }
    poll.set("votes", votes);
    Ok(Transition::Changed(Value::Object(next)))
}

fn interact(input: Object) -> Result<Value, Error> {
    let response =
        reverie_contracts::chat_message::interaction_command(&encode(&Value::Object(input)))
            .map_err(|error| Error::Refused(error.to_string()))?;
    parse(&response)
}

fn rejected(outcome: &Object) -> Result<Transition, Error> {
    match (outcome.get("code"), outcome.get("error")) {
        (Some(Value::String(code)), Some(Value::String(error))) => Ok(Transition::Rejected {
            code: String::from_utf16_lossy(code),
            error: String::from_utf16_lossy(error),
        }),
        _ => Err(Error::Refused("Invalid chat message transition".into())),
    }
}

/// Plans the change and, for every change but a reaction, writes its audit record through the shared
/// transition, then reads its outcome.
fn transition(
    audit: &Path,
    stored: &str,
    request: &EditRequest<'_>,
    pins: &PinContext,
) -> Result<Transition, Error> {
    let mut action = Object::default();
    action.set("by", text(request.by));
    match request.change {
        Change::React { emoji, on } => return react(stored, emoji, on),
        Change::Vote { options } => return vote(stored, options, request.at),
        Change::Edit { text: replacement } => {
            action.set("kind", text("edit"));
            action.set("text", text(replacement));
            action.set("ownerVerified", Value::Bool(true));
        }
        Change::Delete { rank } => {
            action.set("kind", text("delete"));
            action.set("rank", Value::Number(rank));
        }
        Change::Restore => action.set("kind", text("restore")),
        Change::Pin { on } => {
            action.set("kind", text("pin"));
            action.set("byKind", text("user"));
            action.set("on", Value::Bool(on));
            action.set("direct", Value::Bool(pins.direct));
            action.set("count", Value::Number(pins.count as f64));
        }
        Change::ClosePoll => {
            // The console closes as the "user" recipient, not under the owner's display name.
            action.set("kind", text("closePoll"));
            action.set("by", text("user"));
            action.set("coordinator", Value::Bool(false));
            action.set("closesOthers", Value::Bool(false));
        }
    }
    let mut input = Object::default();
    input.set("message", parse(stored)?);
    input.set("action", Value::Object(action));
    input.set("at", Value::Number(request.at as f64));
    let response = chat_audit::mutate(audit, &encode(&Value::Object(input)))?;
    let Value::Object(mut outcome) = parse(&response)? else {
        return Err(Error::Refused("Invalid chat message transition".into()));
    };
    if let Some(message) = outcome.remove_named("message") {
        return Ok(Transition::Changed(message));
    }
    if matches!(outcome.get("unchanged"), Some(Value::Bool(true))) {
        return Ok(Transition::Unchanged);
    }
    rejected(&outcome)
}

/// The members the original was delivered to, each queued the edited message with the same wake.
/// Phones are not rung again for an edit.
fn informed(
    root: &Path,
    room: &str,
    original: &str,
    at: i64,
) -> Result<Vec<crate::chat_pending_delivery::Receipt>, Error> {
    let value = parse(original)?;
    let mut message = Message {
        raw: RawValue::from_string(original.to_owned())?,
        value,
    };
    let mut receipts = delivery::plan(root, &serde_json::from_str(room)?, &mut message, None)?;
    for receipt in &mut receipts {
        receipt.at = at as f64;
    }
    Ok(receipts)
}

/// The room's pinned messages that are not deleted, as the console counts them against the pin limit.
fn pinned_count(db: &Connection, room: &str) -> Result<usize, Error> {
    let count: i64 = db
        .prepare_cached(
            "SELECT count(*) FROM messages WHERE room_id = ?
             AND json_extract(data, '$.pinned') IS NOT NULL
             AND COALESCE(json_extract(data, '$.deleted'), 0) = 0",
        )?
        .query_row([room], |row| row.get(0))?;
    Ok(usize::try_from(count).unwrap_or(usize::MAX))
}

/// Every member with a pane is told about a new pin without being woken for it, as the console's notice is.
fn everyone(
    room: &str,
    message: &str,
    at: i64,
) -> Result<Vec<crate::chat_pending_delivery::Receipt>, Error> {
    quietly(room, message, at, |_| true)
}

fn quietly(
    room: &str,
    message: &str,
    at: i64,
    select: impl Fn(&str) -> bool,
) -> Result<Vec<crate::chat_pending_delivery::Receipt>, Error> {
    use crate::chat_pending_delivery::{NATIVE_POST, Receipt, State};
    let room: super::super::agent_messages::AgentRoom = serde_json::from_str(room)?;
    room.pane_members()
        .filter(|member| select(&member.session_id))
        .map(|member| {
            let nonce = crate::private_fs::random_uuid().map_err(std::io::Error::other)?;
            Ok(Receipt {
                id: format!("{NATIVE_POST}{nonce}"),
                session_id: member.session_id.clone(),
                room_id: room.id.clone(),
                message_id: message.to_owned(),
                passive: true,
                at: at as f64,
                state: State::Queued,
            })
        })
        .collect()
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}
