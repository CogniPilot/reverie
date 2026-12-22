//! Plan a session replacement over the rooms already admitted by the caller.
#[cfg(test)]
mod tests;

use super::{Invalid, Result, array, number, object, roster, text, units};
use crate::js_json::{Object, Value};
use reverie_core::chat_room::Refusal;
use std::collections::HashSet;

pub(super) fn execute(command: &Object) -> Result<Value> {
    let source = text(command.get("member"))?;
    let target = text(command.get("successor"))?;
    if source == target {
        return Err(Refusal::SameSession.into());
    }
    let mut handoff = Handoff::default();
    for room in array(command.get("rooms"))? {
        handoff.select(object(Some(room))?, source, command)?;
    }
    if handoff.edits.is_empty() {
        return Ok(Value::Null);
    }
    handoff.complete(command, source, target)
}

#[derive(Default)]
struct Handoff {
    ids: HashSet<Vec<u16>>,
    edits: Vec<Value>,
    original: Vec<Value>,
    owner: Option<Value>,
}

impl Handoff {
    fn select(&mut self, room: &Object, source: &[u16], command: &Object) -> Result<()> {
        let id = text(room.get("id"))?;
        if !self.ids.insert(id.to_vec()) {
            return Err(Invalid::Request.into());
        }
        let Some((member, changes)) = roster::replacement(room, source, command)? else {
            return Ok(());
        };
        if self.edits.is_empty() {
            self.owner = room.get("owner").cloned();
        }
        let mut edit = Object::default();
        edit.set("id", units(id));
        edit.set("changes", changes);
        self.edits.push(Value::Object(edit));

        let mut original = Object::default();
        original.set("roomId", units(id));
        original.set("roomName", units(text(room.get("name"))?));
        original.set("member", member);
        self.original.push(Value::Object(original));
        Ok(())
    }

    fn complete(self, command: &Object, source: &[u16], target: &[u16]) -> Result<Value> {
        let mut retired: Vec<_> = array(command.get("retired"))?
            .iter()
            .filter(|row| !names_session(row, source, target))
            .cloned()
            .collect();
        let mut record = Object::default();
        record.set("sessionId", units(source));
        record.set("name", units(text(command.get("name"))?));
        record.set("successorId", units(target));
        record.set("at", Value::Number(number(command.get("now"))?));
        if let Some(owner) = self.owner {
            record.set("owner", owner);
        }
        record.set("rooms", Value::Array(self.original));
        retired.push(Value::Object(record));

        let mut plan = Object::default();
        plan.set("rooms", Value::Array(self.edits));
        plan.set("retired", Value::Array(retired));
        Ok(Value::Object(plan))
    }
}

fn names_session(row: &Value, source: &[u16], target: &[u16]) -> bool {
    object(Some(row)).is_ok_and(|row| {
        text(row.get("sessionId")).is_ok_and(|session| session == source || session == target)
    })
}
