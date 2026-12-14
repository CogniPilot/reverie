use super::{segment_allowed, wire};
use reverie_contracts::js_json::{Object, Value};

pub(super) struct Room {
    pub id: String,
    pub members: Value,
}

struct Listed {
    id: String,
    name: String,
    label: String,
    members: Value,
}

impl Listed {
    fn parse(value: &Value) -> Option<Self> {
        let value = wire::object(Some(value))?;
        let id = wire::text(value, "id").filter(|id| segment_allowed(id))?;
        let name = wire::text(value, "name").unwrap_or_default();
        let label = if name.is_empty()
            && wire::text(value, "kind").as_deref() == Some("dm")
            && let Some(dm) = wire::array(value.get("dm"))
        {
            dm_label(dm.len()).to_owned()
        } else {
            name.clone()
        };
        let members = value
            .get("members")
            .filter(|list| wire::array(Some(list)).is_some())
            .cloned()
            .unwrap_or(Value::Array(Vec::new()));
        Some(Self {
            id,
            name,
            label,
            members,
        })
    }

    fn matches(&self, selector: &str) -> bool {
        let wanted = selector.trim().to_lowercase();
        self.id == selector
            || (selector.encode_utf16().count() >= 8 && self.id.starts_with(selector))
            || self.name.to_lowercase() == wanted
            || self.label.to_lowercase() == wanted
    }

    fn selected(self) -> Room {
        Room {
            id: self.id,
            members: self.members,
        }
    }
}

fn dm_label(participants: usize) -> &'static str {
    if participants > 2 {
        "Group message"
    } else {
        "Direct message"
    }
}

pub(super) fn resolve(data: &Object, selector: Option<&str>) -> Result<Room, String> {
    let records = wire::array(data.get("rooms")).ok_or("Office did not return a room list")?;
    let rooms: Vec<_> = records.iter().filter_map(Listed::parse).collect();
    if let Some(selector) = selector {
        return named(rooms, selector);
    }
    let selected = match rooms.len() {
        0 => return Err("This session is not in any visible chatroom".to_owned()),
        1 => 0,
        _ => recent_room(data, &rooms).ok_or_else(|| {
            let available = rooms
                .iter()
                .map(|room| format!("{:?} ({:?})", room.label, room.id))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Choose a room with --room. Visible rooms: {available}")
        })?,
    };
    rooms
        .into_iter()
        .nth(selected)
        .map(Listed::selected)
        .ok_or_else(|| "Office room selection changed".to_owned())
}

fn named(mut rooms: Vec<Listed>, selector: &str) -> Result<Room, String> {
    let mut indices = rooms
        .iter()
        .enumerate()
        .filter_map(|(index, room)| room.matches(selector).then_some(index))
        .collect::<Vec<_>>();
    if indices.is_empty() {
        let selector = selector.trim();
        if let Some(id) = selector.get(3..).filter(|_| {
            selector
                .get(..3)
                .is_some_and(|s| s.eq_ignore_ascii_case("dm:"))
        }) {
            indices.extend(
                rooms
                    .iter()
                    .enumerate()
                    .filter_map(|(index, room)| room.matches(id).then_some(index)),
            );
        }
    }
    match indices.as_slice() {
        [index] => Ok(rooms.swap_remove(*index).selected()),
        [] => Err(format!("no chatroom matches {selector:?}")),
        _ => {
            let names = indices
                .into_iter()
                .map(|index| format!("{:?} ({:?})", rooms[index].label, rooms[index].id))
                .collect::<Vec<_>>()
                .join(", ");
            Err(format!(
                "{selector:?} matches several chatrooms: {names}. Use the room ID."
            ))
        }
    }
}

fn recent_room(data: &Object, rooms: &[Listed]) -> Option<usize> {
    let room_ids = wire::object(data.get("lastDelivery"))
        .and_then(|delivery| wire::array(delivery.get("roomIds")))?;
    let mut visible = room_ids.iter().filter_map(|id| {
        let id = String::from_utf16(wire::units(Some(id))?).ok()?;
        rooms.iter().position(|room| room.id == id)
    });
    visible.next().filter(|_| visible.next().is_none())
}
