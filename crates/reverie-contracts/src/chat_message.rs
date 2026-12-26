//! The existing message and audit wire shapes for edit, soft delete and restore.
mod interaction;

use crate::js_json::{self, Object, Value};
pub use interaction::execute as interaction_command;
pub use reverie_core::chat_interaction::MAX_PINS;
use reverie_core::chat_message::{self, Action, Change, Current, Refusal};
use std::fmt;

#[derive(Debug)]
pub struct InvalidMutation;

impl fmt::Display for InvalidMutation {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Invalid chat message mutation")
    }
}

impl std::error::Error for InvalidMutation {}

pub enum Pending {
    Complete(String),
    Append(Audited),
    Restore(Restore),
}

pub struct Audited {
    pub audit: String,
    pub response: String,
}

pub struct Restore {
    room: Vec<u16>,
    message: Vec<u16>,
    audit: Object,
}

impl Restore {
    /// An unrelated, torn or invalid line cannot supply the original.
    pub fn original(&self, line: &str) -> Option<Object> {
        let Value::Object(record) = decode(line).ok()? else {
            return None;
        };
        if !is_text(record.get("action"), "delete") || text(record.get("roomId")).ok()? != self.room
        {
            return None;
        }
        let original = object(record.get("message")).ok()?;
        let key = Identity::read(original).ok()?;
        if key.room != self.room || key.message != self.message || !restorable(original) {
            return None;
        }
        Some(original.clone())
    }

    pub fn finish(self, original: Option<Object>) -> Result<Audited, String> {
        match original {
            Some(original) => Ok(audited(self.audit, original)),
            None => Err(refusal("NOT_FOUND", "The original is not in the audit log")),
        }
    }
}

struct Identity<'a> {
    room: &'a [u16],
    message: &'a [u16],
}

impl<'a> Identity<'a> {
    fn read(message: &'a Object) -> Result<Self, InvalidMutation> {
        Ok(Self {
            room: text(message.get("roomId"))?,
            message: text(message.get("id"))?,
        })
    }
}

struct Request<'a> {
    message: &'a Object,
    action: Action<'a>,
    by: &'a [u16],
    at: f64,
}

impl<'a> Request<'a> {
    fn read(input: &'a Object) -> Result<Self, InvalidMutation> {
        let action = object(input.get("action"))?;
        let Some(Value::Number(at)) = input.get("at") else {
            return Err(InvalidMutation);
        };
        let kind = action.get("kind");
        let action_value = if is_text(kind, "edit") {
            Action::Edit {
                text: text(action.get("text"))?,
                owner_verified: matches!(action.get("ownerVerified"), Some(Value::Bool(true))),
            }
        } else if is_text(kind, "delete") {
            Action::Delete {
                rank: match action.get("rank") {
                    Some(Value::Number(rank)) => Some(*rank),
                    _ => None,
                },
            }
        } else if is_text(kind, "restore") {
            Action::Restore
        } else {
            return Err(InvalidMutation);
        };
        Ok(Self {
            message: object(input.get("message"))?,
            action: action_value,
            by: text(action.get("by"))?,
            at: *at,
        })
    }

    fn audit(&self, action: &str, room: &[u16]) -> Object {
        let mut audit = Object::default();
        set(&mut audit, "at", Value::Number(self.at));
        set(&mut audit, "action", string(action));
        set(&mut audit, "roomId", units(room));
        set(&mut audit, "by", units(self.by));
        audit
    }
}

pub fn prepare(raw: &str) -> Result<Pending, InvalidMutation> {
    let input = decode(raw)?;
    let input = object(Some(&input))?;
    let action = object(input.get("action"))?;
    if let Some(pending) = interaction::audited_interaction(input, action)? {
        return Ok(pending);
    }
    let request = Request::read(input)?;
    let message = request.message;
    let key = Identity::read(message)?;
    let from = object(message.get("from"))?;
    let current = Current {
        text: text(message.get("text"))?,
        deleted: marked(message, "deleted"),
        poll: marked(message, "poll"),
        from_user: is_text(from.get("kind"), "user"),
        has_attachments: has_attachments(message),
    };
    let change = match chat_message::plan(&current, request.action) {
        Ok(change) => change,
        Err(error) => return Ok(Pending::Complete(refused(error))),
    };
    Ok(match change {
        Change::Unchanged => Pending::Complete(r#"{"unchanged":true}"#.to_owned()),
        Change::Edit {
            requested,
            body,
            drop_mark,
        } => {
            let mut audit = request.audit("edit", key.room);
            set(&mut audit, "messageId", units(key.message));
            set(&mut audit, "before", units(current.text));
            set(&mut audit, "after", units(requested));
            Pending::Append(audited(
                audit,
                edited(message, from, body, request.at, drop_mark),
            ))
        }
        Change::Delete { rank } => {
            let mut audit = request.audit("delete", key.room);
            set(&mut audit, "message", Value::Object(message.clone()));
            Pending::Append(audited(audit, tombstone(&request, rank)?))
        }
        Change::Restore => {
            let mut audit = request.audit("restore", key.room);
            set(&mut audit, "messageId", units(key.message));
            Pending::Restore(Restore {
                room: key.room.to_vec(),
                message: key.message.to_vec(),
                audit,
            })
        }
    })
}

fn edited(message: &Object, from: &Object, body: &[u16], at: f64, drop_mark: bool) -> Object {
    let mut next = message.clone();
    let mut edited = Object::default();
    set(&mut edited, "at", Value::Number(at));
    set(&mut next, "text", units(body));
    set(&mut next, "edited", Value::Object(edited));
    if drop_mark && from.get("mark").is_some() {
        let mut sender = Object::default();
        for (key, value) in from.entries().iter().filter(|(key, _)| !equal(key, "mark")) {
            sender.insert(key.clone(), value.clone());
        }
        set(&mut next, "from", Value::Object(sender));
    }
    next
}

fn tombstone(request: &Request<'_>, rank: Option<f64>) -> Result<Object, InvalidMutation> {
    let mut next = Object::default();
    for field in ["id", "roomId", "at", "from", "to"] {
        set(
            &mut next,
            field,
            request.message.get(field).ok_or(InvalidMutation)?.clone(),
        );
    }
    let mut deleted = Object::default();
    set(&mut deleted, "at", Value::Number(request.at));
    set(&mut deleted, "by", units(request.by));
    if let Some(rank) = rank {
        set(&mut deleted, "byRank", Value::Number(rank));
    }
    if let Some(attachments) = request
        .message
        .get("attachments")
        .filter(|_| has_attachments(request.message))
    {
        set(&mut deleted, "attachments", attachments.clone());
    }
    set(&mut next, "text", string(""));
    set(&mut next, "deleted", Value::Object(deleted));
    Ok(next)
}

fn audited(audit: Object, next: Object) -> Audited {
    let mut result = Object::default();
    set(&mut result, "message", Value::Object(next));
    Audited {
        audit: encode(audit),
        response: encode(result),
    }
}

fn refused(error: Refusal) -> String {
    let (code, message) = match error {
        Refusal::Deleted => ("CONFLICT", "That message was deleted"),
        Refusal::Poll => ("INVALID_INPUT", "A poll cannot be edited"),
        Refusal::OtherSender => ("INVALID_INPUT", "Only your own messages can be edited"),
        Refusal::Empty => ("INVALID_INPUT", "Empty message"),
        Refusal::AlreadyDeleted => ("CONFLICT", "Already deleted"),
        Refusal::NotDeleted => ("CONFLICT", "That message is not deleted"),
    };
    refusal(code, message)
}

fn refusal(code: &str, message: &str) -> String {
    let mut result = Object::default();
    set(&mut result, "code", string(code));
    set(&mut result, "error", string(message));
    encode(result)
}

fn restorable(message: &Object) -> bool {
    !marked(message, "deleted")
        && matches!(message.get("at"), Some(Value::Number(_)))
        && text(message.get("text")).is_ok()
        && object(message.get("from")).is_ok_and(|from| text(from.get("kind")).is_ok())
        && (is_text(message.get("to"), "all") || matches!(message.get("to"), Some(Value::Array(_))))
}

fn has_attachments(message: &Object) -> bool {
    matches!(message.get("attachments"), Some(Value::Array(items)) if !items.is_empty())
}

fn marked(message: &Object, field: &str) -> bool {
    matches!(message.get(field), Some(Value::Object(_)))
}

fn equal(text: &[u16], word: &str) -> bool {
    text.iter().copied().eq(word.encode_utf16())
}

fn is_text(value: Option<&Value>, word: &str) -> bool {
    matches!(value, Some(Value::String(text)) if equal(text, word))
}

fn units(value: &[u16]) -> Value {
    Value::String(value.to_vec())
}

fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn text(value: Option<&Value>) -> Result<&[u16], InvalidMutation> {
    match value {
        Some(Value::String(value)) => Ok(value),
        _ => Err(InvalidMutation),
    }
}

fn object(value: Option<&Value>) -> Result<&Object, InvalidMutation> {
    match value {
        Some(Value::Object(value)) => Ok(value),
        _ => Err(InvalidMutation),
    }
}

fn decode(raw: &str) -> Result<Value, InvalidMutation> {
    js_json::parse(raw, crate::settings_v1::MAX_DEPTH).map_err(|_| InvalidMutation)
}

fn encode(object: Object) -> String {
    let mut output = String::new();
    js_json::stringify(&Value::Object(object), &mut output);
    output
}

fn set(object: &mut Object, key: &str, value: Value) {
    object.insert(key.encode_utf16().collect(), value);
}
