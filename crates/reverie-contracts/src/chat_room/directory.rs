use super::{
    Error, Invalid, Result, equal, ids, list, number, object, optional_text, placement, put,
    refusal_details, string, text, units,
};
use crate::js_json::{self, Object, Value};
use reverie_core::chat_room::{self, Direct, Kind, Placement, Room};

#[derive(Debug, PartialEq)]
pub enum Directory {
    Created(Object),
    DirectCreated(Object),
    DirectExisting(Vec<u16>),
    Found(Option<Vec<u16>>),
    Positioned(Vec<Vec<u16>>),
}

#[derive(Debug, PartialEq)]
pub enum DirectoryOutcome {
    Applied(Directory),
    Refused { code: &'static str, message: String },
}

pub fn directory_command(
    request: &str,
    rooms: &[Room<'_>],
    new_id: impl FnOnce() -> std::result::Result<String, String>,
) -> std::result::Result<DirectoryOutcome, Invalid> {
    let value =
        js_json::parse(request, crate::settings_v1::MAX_DEPTH).map_err(|_| Invalid::Request)?;
    let command = object(Some(&value))?;
    let action = String::from_utf16(text(command.get("op"))?).map_err(|_| Invalid::Request)?;
    match execute(&action, command, rooms, new_id) {
        Ok(result) => Ok(DirectoryOutcome::Applied(result)),
        Err(Error::Refused(refusal)) => {
            let (code, message) = refusal_details(refusal);
            Ok(DirectoryOutcome::Refused { code, message })
        }
        Err(Error::Invalid(error)) => Err(error),
    }
}

fn execute(
    action: &str,
    command: &Object,
    rooms: &[Room<'_>],
    new_id: impl FnOnce() -> std::result::Result<String, String>,
) -> Result<Directory> {
    match action {
        "create" => create(command, rooms, new_id).map(Directory::Created),
        "openDm" => open_dm(command, rooms, new_id),
        "findDm" => {
            let a = text(command.get("a"))?;
            let b = text(command.get("b"))?;
            Ok(Directory::Found(
                chat_room::find_pair(rooms, [a, b]).map(<[u16]>::to_vec),
            ))
        }
        "order" => {
            let ids = ids(command.get("ids"))?;
            let placed = chat_room::order(rooms, &ids);
            Ok(Directory::Positioned(
                placed.into_iter().map(<[u16]>::to_vec).collect(),
            ))
        }
        _ => Err(Invalid::Request.into()),
    }
}

fn create(
    command: &Object,
    rooms: &[Room<'_>],
    new_id: impl FnOnce() -> std::result::Result<String, String>,
) -> Result<Object> {
    let name = chat_room::channel_name(rooms, text(command.get("name"))?)?;
    let placement = chat_room::placement_for(Kind::Channel, placement(command)?)?;
    let mut room = new_room(command, name, new_id, None)?;
    place(&mut room, placement);
    Ok(room)
}

fn open_dm(
    command: &Object,
    rooms: &[Room<'_>],
    new_id: impl FnOnce() -> std::result::Result<String, String>,
) -> Result<Directory> {
    let participants = ids(command.get("participants"))?;
    let name = optional_text(command.get("name"))?.unwrap_or_default();
    match chat_room::direct(rooms, participants, name)? {
        Direct::Existing(id) => Ok(Directory::DirectExisting(id.to_vec())),
        Direct::New { participants, name } => {
            new_room(command, name, new_id, Some(&participants)).map(Directory::DirectCreated)
        }
    }
}

fn new_room(
    command: &Object,
    name: &[u16],
    new_id: impl FnOnce() -> std::result::Result<String, String>,
    participants: Option<&[&[u16]]>,
) -> Result<Object> {
    let now = number(command.get("now"))?;
    let owner = optional_text(command.get("owner"))?;
    let id = new_id().map_err(Invalid::Identity)?;
    let mut room = Object::default();
    put(&mut room, "id", string(&id));
    put(&mut room, "name", units(name));
    if let Some(dm) = participants {
        put(&mut room, "kind", string("dm"));
        put(&mut room, "dm", list(dm));
    }
    if let Some(owner) = owner {
        put(&mut room, "owner", units(owner));
    }
    put(&mut room, "createdAt", Value::Number(now));
    put(&mut room, "userReadAt", Value::Number(now));
    let members = participants
        .unwrap_or_default()
        .iter()
        .filter(|id| !equal(id, "user"))
        .map(|id| new_member(id, now))
        .collect();
    put(&mut room, "members", Value::Array(members));
    put(&mut room, "messages", Value::Array(Vec::new()));
    Ok(room)
}

fn new_member(session: &[u16], now: f64) -> Value {
    let mut member = Object::default();
    put(&mut member, "sessionId", units(session));
    put(&mut member, "role", string("agent"));
    put(&mut member, "goal", string(""));
    put(&mut member, "progress", string(""));
    put(&mut member, "joinedAt", Value::Number(now));
    put(&mut member, "updatedAt", Value::Number(now));
    Value::Object(member)
}

pub(super) fn place(output: &mut Object, placement: Placement<'_>) {
    for (key, value) in [
        ("workspace", placement.workspace),
        ("category", placement.category),
    ] {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            put(output, key, units(value));
        }
    }
}
