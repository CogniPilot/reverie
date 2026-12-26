//! A member's own settings change its record inside the room.
use super::{
    Decision, Error, Planned, Revision, StoredRoom, apply_fields, decide, encode, invalid_decision,
    operation, selected, text,
};
use reverie_contracts::js_json::{Object, Value};
use serde_json::value::RawValue;

pub(super) fn notify<'a>(
    stored: &'a StoredRoom,
    member: &str,
    mentions: bool,
) -> Result<Planned<'a>, Error> {
    let mut command = operation("notify");
    command.set("member", text(member));
    command.set("mode", text(if mentions { "mentions" } else { "all" }));
    let mut room = selected(&stored.record, &["kind", "dm", "archivedAt", "members"]);
    if room.get("members").is_none() {
        room.set("members", Value::Array(Vec::new()));
    }
    command.set("room", Value::Object(room));
    let changes = match decide(command)? {
        Decision::Value(Value::Object(changes)) => changes,
        Decision::Value(_) => return Err(invalid_decision()),
        Decision::Refused(refusal) => return Ok(Planned::Refused(refusal)),
    };
    let mut record = stored.record.clone();
    let mut reply = Object::default();
    reply.set("member", Value::Object(edit_seats(&mut record, &changes)?));
    Ok(Planned::Revision(Box::new(Revision {
        stored,
        record,
        reply: RawValue::from_string(encode(&Value::Object(reply)))?,
        announcement: None,
    })))
}

/// Apply member patches in place and return the selected member. A settings change
/// never adds, removes or reorders a seat.
fn edit_seats(record: &mut Object, changes: &Object) -> Result<Object, Error> {
    if ["created", "keep", "dm"]
        .iter()
        .any(|effect| changes.get(effect).is_some())
    {
        return Err(invalid_decision());
    }
    let (Some(Value::Array(members)), Some(Value::Array(patches)), Some(Value::Number(selected))) = (
        record.get_mut("members"),
        changes.get("patches"),
        changes.get("selected"),
    ) else {
        return Err(invalid_decision());
    };
    for patch in patches {
        let Value::Array(patch) = patch else {
            return Err(invalid_decision());
        };
        let [Value::Number(index), Value::Object(fields)] = patch.as_slice() else {
            return Err(invalid_decision());
        };
        let Some(Value::Object(member)) = members.get_mut(*index as usize) else {
            return Err(invalid_decision());
        };
        apply_fields(member, fields.clone());
    }
    match members.get(*selected as usize) {
        Some(Value::Object(member)) => Ok(member.clone()),
        _ => Err(invalid_decision()),
    }
}
