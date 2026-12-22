//! Plan each roster change on the observed room before publishing any effects.
mod edits;
mod profile;

use super::{
    Invalid, Result, array, dm_array, equal, flag, kind, list, number, object, participants, put,
    string, text,
};
use crate::js_json::{Object, Value};
use reverie_core::chat_room::{self, Kind, Refusal};
use std::collections::BTreeMap;

#[derive(Default)]
struct Changes {
    by_index: BTreeMap<usize, Object>,
    created: Option<Object>,
    keep: Option<Vec<usize>>,
    dm: Option<Value>,
    selected: Option<usize>,
    changed: bool,
}

impl Changes {
    fn patch(&mut self, index: usize) -> &mut Object {
        self.by_index.entry(index).or_default()
    }

    fn set_peers(&mut self, peers: Option<Vec<&[u16]>>) {
        self.dm = peers.map(|peers| list(&peers));
    }

    fn encode(self) -> Value {
        let mut result = Object::default();
        let patches = self.by_index.into_iter().map(encode_patch).collect();
        put(&mut result, "patches", Value::Array(patches));
        if let Some(created) = self.created {
            put(&mut result, "created", Value::Object(created));
        }
        if let Some(keep) = self.keep {
            put(
                &mut result,
                "keep",
                Value::Array(keep.into_iter().map(slot).collect()),
            );
        }
        if let Some(dm) = self.dm {
            put(&mut result, "dm", dm);
        }
        if let Some(selected) = self.selected {
            put(&mut result, "selected", slot(selected));
        }
        put(&mut result, "changed", Value::Bool(self.changed));
        Value::Object(result)
    }
}

fn slot(index: usize) -> Value {
    Value::Number(index as f64)
}

fn encode_patch((index, fields): (usize, Object)) -> Value {
    Value::Array(vec![slot(index), Value::Object(fields)])
}

struct Roster<'a> {
    kind: Kind<'a>,
    direct: bool,
    archived: bool,
    members: Vec<&'a Object>,
}

impl Roster<'_> {
    fn position(&self, id: &[u16]) -> Option<usize> {
        self.members
            .iter()
            .position(|member| matches_member(member, id))
    }
}

pub(super) fn execute(action: &str, command: &Object) -> Result<Value> {
    if action == "initialMembers" {
        return initial_members(command);
    }
    let room = object(command.get("room"))?;
    let dm = if matches!(action, "join" | "depart" | "replace") {
        participants(room)?
    } else {
        None
    };
    let roster = read(room, &dm)?;
    let mut changes = Changes::default();
    apply(action, command, &roster, &mut changes)?;
    Ok(changes.encode())
}

fn read<'a>(room: &'a Object, dm: &'a Option<Vec<&'a [u16]>>) -> Result<Roster<'a>> {
    Ok(Roster {
        kind: kind(dm),
        direct: dm_array(room).is_some_and(|dm| dm.len() >= 2),
        archived: truthy(room.get("archivedAt")),
        members: array(room.get("members"))?
            .iter()
            .map(|member| object(Some(member)))
            .collect::<std::result::Result<_, _>>()?,
    })
}

pub(super) fn replacement(
    room: &Object,
    id: &[u16],
    command: &Object,
) -> Result<Option<(Value, Value)>> {
    let dm = participants(room)?;
    let roster = read(room, &dm)?;
    let Some(index) = roster.position(id) else {
        return Ok(None);
    };
    let original = Value::Object(roster.members[index].clone());
    let mut changes = Changes::default();
    edits::replace(&mut changes, &roster, id, command)?;
    Ok(Some((original, changes.encode())))
}

fn apply(action: &str, command: &Object, roster: &Roster<'_>, changes: &mut Changes) -> Result<()> {
    if action == "appoint" {
        let target = command.get("member");
        let target = if matches!(target, Some(Value::Null)) {
            None
        } else {
            Some(text(target)?)
        };
        return edits::appoint(
            changes,
            roster,
            target,
            number(command.get("now"))?,
            flag(command.get("pollingLead"))?,
        );
    }
    let id = text(command.get("member"))?;
    match action {
        "join" => edits::join(changes, roster, id, command),
        "depart" => {
            edits::depart(changes, roster, id);
            Ok(())
        }
        "replace" => edits::replace(changes, roster, id, command),
        "status" => profile::status(changes, roster, id, command),
        "notify" => notify(changes, roster, id, command),
        _ => Err(Invalid::Request.into()),
    }
}

fn notify(changes: &mut Changes, roster: &Roster<'_>, id: &[u16], command: &Object) -> Result<()> {
    let index = roster.position(id).ok_or(Refusal::MissingMember)?;
    let mode = text(command.get("mode"))?;
    let value = if equal(mode, "mentions") {
        string("mentions")
    } else if equal(mode, "all") {
        Value::Null
    } else {
        return Err(Invalid::Request.into());
    };
    put(changes.patch(index), "notify", value);
    changes.selected = Some(index);
    Ok(())
}

fn initial_members(command: &Object) -> Result<Value> {
    let count = number(command.get("count"))?;
    if !(0.0..=f64::from(u32::MAX)).contains(&count) || count.fract() != 0.0 {
        return Err(Invalid::Request.into());
    }
    chat_room::check_initial_members(count as usize)?;
    Ok(Value::Null)
}

fn matches_member(record: &Object, id: &[u16]) -> bool {
    text(record.get("sessionId")).is_ok_and(|seen| seen == id)
}

fn coordinator(record: &Object) -> bool {
    text(record.get("role")).is_ok_and(|role| equal(role, "coordinator"))
}

fn truthy(value: Option<&Value>) -> bool {
    value.is_some_and(crate::js_json::truthy)
}

fn updated(record: &mut Object, now: f64) {
    put(record, "updatedAt", Value::Number(now));
}
