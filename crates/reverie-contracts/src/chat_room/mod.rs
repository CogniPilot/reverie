//! JSON boundary for room directory commands and room state transitions.
mod directory;
mod handoff;
mod mutation;
mod roster;
#[cfg(test)]
mod tests;

use crate::js_json::{self, Object, Value};
pub use directory::{Directory, DirectoryOutcome, directory_command};
use reverie_core::chat_room::{Kind, Placement, Refusal};
use std::fmt::{self, Display, Formatter};

#[derive(Debug)]
pub enum Invalid {
    Request,
    Identity(String),
}

impl Display for Invalid {
    fn fmt(&self, out: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Request => out.write_str("Invalid chat room command"),
            Self::Identity(reason) => write!(out, "Could not generate a chat room ID: {reason}"),
        }
    }
}

impl std::error::Error for Invalid {}

enum Error {
    Invalid(Invalid),
    Refused(Refusal),
}

impl From<Invalid> for Error {
    fn from(error: Invalid) -> Self {
        Self::Invalid(error)
    }
}

impl From<Refusal> for Error {
    fn from(error: Refusal) -> Self {
        Self::Refused(error)
    }
}

type Result<T> = std::result::Result<T, Error>;

pub fn execute(request: &str) -> std::result::Result<String, Invalid> {
    let value =
        js_json::parse(request, crate::settings_v1::MAX_DEPTH).map_err(|_| Invalid::Request)?;
    encode_response(run(value))
}

fn run(value: Value) -> Result<Value> {
    let command = object(Some(&value))?;
    let action = String::from_utf16(text(command.get("op"))?).map_err(|_| Invalid::Request)?;
    match action.as_str() {
        "join" | "depart" | "replace" | "initialMembers" | "appoint" | "notify" | "status" => {
            roster::execute(&action, command)
        }
        "replaceSession" => handoff::execute(command),
        _ => mutation::settings(&action, command),
    }
}

fn encode_response(result: Result<Value>) -> std::result::Result<String, Invalid> {
    let mut response = Object::default();
    match result {
        Ok(value) => put(&mut response, "value", value),
        Err(Error::Refused(refusal)) => {
            let (code, message) = refusal_details(refusal);
            put(&mut response, "code", string(code));
            put(&mut response, "error", string(&message));
        }
        Err(Error::Invalid(error)) => return Err(error),
    }
    let mut output = String::new();
    js_json::stringify(&Value::Object(response), &mut output);
    Ok(output)
}

fn refusal_details(refusal: Refusal) -> (&'static str, String) {
    use Refusal::*;
    use reverie_core::chat_room as domain;
    let (code, message) = match refusal {
        RoomLimit => (
            "CONFLICT",
            format!("At most {} chatrooms", domain::MAX_ROOMS),
        ),
        DirectLimit => (
            "CONFLICT",
            format!("At most {} direct messages", domain::MAX_DMS),
        ),
        ParticipantLimit => (
            "INVALID_INPUT",
            format!(
                "A group direct message has at most {} people",
                domain::MAX_DM_PARTICIPANTS
            ),
        ),
        MemberLimit => (
            "CONFLICT",
            format!("At most {} members", domain::MAX_MEMBERS),
        ),
        InitialMemberLimit => (
            "CONFLICT",
            format!(
                "At most {} members per room, the coordinator included",
                domain::MAX_MEMBERS
            ),
        ),
        other => {
            return fixed_refusal(other).map_or(
                ("INVALID_INPUT", "Invalid chat room change".to_owned()),
                |(code, text)| (code, text.to_owned()),
            );
        }
    };
    (code, message)
}

fn fixed_refusal(refusal: Refusal) -> Option<(&'static str, &'static str)> {
    use Refusal::*;
    Some(match refusal {
        MissingName => ("INVALID_INPUT", "A chatroom needs a name"),
        MissingParticipants => (
            "INVALID_INPUT",
            "A direct message needs two different participants",
        ),
        DirectPlacement => ("CONFLICT", "A direct message has no workspace or category"),
        DirectArchive => ("CONFLICT", "A direct message cannot be archived"),
        DirectWake => ("CONFLICT", "A direct message always wakes its other member"),
        DirectVisibility => ("CONFLICT", "A direct message is always private"),
        DirectTopic => ("INVALID_INPUT", "A direct message has no topic"),
        PairName => ("CONFLICT", "A two-person direct message cannot be renamed"),
        Archived => ("CONFLICT", "This room is archived"),
        DirectCoordinator => ("INVALID_INPUT", "A direct message has no coordinator"),
        PairJoin => (
            "CONFLICT",
            "A two-person direct message stays between those two",
        ),
        MissingMember => ("NOT_FOUND", "No such member"),
        StatusMembership => ("NOT_FOUND", "Not a member of this room"),
        SameSession => ("INVALID_INPUT", "That is the same session"),
        CoordinatorMembership => (
            "INVALID_INPUT",
            "The coordinator must be a member of the room",
        ),
        PostOnlyVoice => ("INVALID_INPUT", "A post-only member cannot be the voice"),
        PostOnlyCoordinator => ("INVALID_INPUT", "A post-only member cannot coordinate"),
        InvalidIcon => (
            "INVALID_INPUT",
            "An icon is one emoji or at most two characters",
        ),
        InvalidAvatar => ("INVALID_INPUT", "Not a profile image of this server"),
        RoomLimit | DirectLimit | ParticipantLimit | MemberLimit | InitialMemberLimit => {
            return None;
        }
    })
}

fn object(value: Option<&Value>) -> std::result::Result<&Object, Invalid> {
    match value {
        Some(Value::Object(object)) => Ok(object),
        _ => Err(Invalid::Request),
    }
}

fn text(value: Option<&Value>) -> std::result::Result<&[u16], Invalid> {
    match value {
        Some(Value::String(text)) => Ok(text),
        _ => Err(Invalid::Request),
    }
}

fn optional_text(value: Option<&Value>) -> std::result::Result<Option<&[u16]>, Invalid> {
    value.map(|value| text(Some(value))).transpose()
}

fn array(value: Option<&Value>) -> std::result::Result<&[Value], Invalid> {
    match value {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(Invalid::Request),
    }
}

fn ids(value: Option<&Value>) -> std::result::Result<Vec<&[u16]>, Invalid> {
    array(value)?.iter().map(|item| text(Some(item))).collect()
}

fn number(value: Option<&Value>) -> std::result::Result<f64, Invalid> {
    match value {
        Some(Value::Number(value)) => Ok(*value),
        _ => Err(Invalid::Request),
    }
}

fn signed_bound(value: Option<&Value>) -> std::result::Result<Option<f64>, Invalid> {
    value
        .map(|value| match value {
            Value::Null => Ok(f64::NAN),
            Value::String(text) if equal(text, "Infinity") => Ok(f64::INFINITY),
            _ => number(Some(value)),
        })
        .transpose()
}

fn flag(value: Option<&Value>) -> std::result::Result<bool, Invalid> {
    match value {
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(Invalid::Request),
    }
}

fn equal(units: &[u16], other: &str) -> bool {
    units.iter().copied().eq(other.encode_utf16())
}

fn string(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}

fn put(object: &mut Object, key: &str, value: Value) {
    object.insert(key.encode_utf16().collect(), value);
}

fn units(text: &[u16]) -> Value {
    Value::String(text.to_vec())
}

fn list(values: &[&[u16]]) -> Value {
    Value::Array(values.iter().map(|text| units(text)).collect())
}

fn placement(input: &Object) -> Result<Placement<'_>> {
    Ok(Placement {
        workspace: optional_text(input.get("workspace"))?,
        category: optional_text(input.get("category"))?,
    })
}

fn participants(room: &Object) -> std::result::Result<Option<Vec<&[u16]>>, Invalid> {
    dm_array(room)
        .filter(|dm| dm.len() >= 2)
        .map(|dm| dm.iter().map(|value| text(Some(value))).collect())
        .transpose()
}

fn dm_array(room: &Object) -> Option<&[Value]> {
    if !text(room.get("kind")).is_ok_and(|kind| equal(kind, "dm")) {
        return None;
    }
    array(room.get("dm")).ok()
}

fn kind<'a>(dm: &'a Option<Vec<&'a [u16]>>) -> Kind<'a> {
    Kind::from_participants(dm.as_deref())
}
