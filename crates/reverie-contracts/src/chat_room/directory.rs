use super::{
    Invalid, Result, array, dm_array, equal, ids, list, number, object, optional_text, placement,
    put, string, text, units,
};
use crate::js_json::{Object, Value};
use reverie_core::chat_room::{self, Direct, DirectoryKind, Kind, Placement, Room};

fn read(entry: &Value) -> Result<Room<'_>> {
    let room = object(Some(entry))?;
    let dm = dm_array(room).unwrap_or_default();
    let kind = match dm {
        [Value::String(a), Value::String(b)] => DirectoryKind::Direct(Some([a, b])),
        dm if dm.len() >= 2 => DirectoryKind::Direct(None),
        _ => DirectoryKind::Channel,
    };
    Ok(Room {
        id: text(room.get("id"))?,
        created_at: number(room.get("createdAt")).unwrap_or(f64::NAN),
        kind,
    })
}

pub(super) fn execute(
    action: &str,
    command: &Object,
    new_id: impl FnOnce() -> std::result::Result<String, String>,
) -> Result<Value> {
    let rooms: Vec<_> = array(command.get("rooms"))?
        .iter()
        .map(read)
        .collect::<Result<_>>()?;
    match action {
        "create" => create(command, &rooms, new_id),
        "openDm" => open_dm(command, &rooms, new_id),
        "findDm" => {
            let a = text(command.get("a"))?;
            let b = text(command.get("b"))?;
            Ok(chat_room::find_pair(&rooms, [a, b]).map_or(Value::Null, units))
        }
        "order" => {
            let ids = ids(command.get("ids"))?;
            let placed = chat_room::order(&rooms, &ids);
            Ok(Value::Array(
                placed
                    .iter()
                    .enumerate()
                    .map(|(index, id)| position(id, index + 1))
                    .collect(),
            ))
        }
        _ => Err(Invalid::Request.into()),
    }
}

fn create(
    command: &Object,
    rooms: &[Room<'_>],
    new_id: impl FnOnce() -> std::result::Result<String, String>,
) -> Result<Value> {
    let name = chat_room::channel_name(rooms, text(command.get("name"))?)?;
    let placement = chat_room::placement_for(Kind::Channel, placement(command)?)?;
    let mut room = new_room(command, name, new_id, None)?;
    place(&mut room, placement);
    Ok(Value::Object(room))
}

fn open_dm(
    command: &Object,
    rooms: &[Room<'_>],
    new_id: impl FnOnce() -> std::result::Result<String, String>,
) -> Result<Value> {
    let participants = ids(command.get("participants"))?;
    let name = optional_text(command.get("name"))?.unwrap_or_default();
    let mut outcome = Object::default();
    match chat_room::direct(rooms, participants, name)? {
        Direct::Existing(id) => put(&mut outcome, "existing", units(id)),
        Direct::New { participants, name } => {
            let room = new_room(command, name, new_id, Some(&participants))?;
            put(&mut outcome, "room", Value::Object(room));
        }
    }
    Ok(Value::Object(outcome))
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

fn position(id: &[u16], rank: usize) -> Value {
    let mut item = Object::default();
    put(&mut item, "id", units(id));
    put(&mut item, "position", Value::Number(rank as f64));
    Value::Object(item)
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
