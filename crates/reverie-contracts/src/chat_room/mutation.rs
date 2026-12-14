use super::{
    Invalid, Result, equal, flag, kind, list, number, object, optional_text, participants,
    placement, put, signed_bound, string, text, units,
};
use crate::js_json::{Object, Value};
use reverie_core::chat_room::{self, Join, Kind, Wake};

pub(super) fn settings(action: &str, command: &Object) -> Result<Value> {
    let room = object(command.get("room"))?;
    let dm = participants(room)?;
    let kind = kind(&dm);
    let mut patch = Object::default();
    match action {
        "edit" => edit(&mut patch, command, kind)?,
        "place" => {
            let change = chat_room::placement_for(kind, placement(command)?)?;
            for (key, value) in [
                ("workspace", change.workspace),
                ("category", change.category),
            ] {
                if let Some(value) = value {
                    put(&mut patch, key, removable_text(value));
                }
            }
        }
        "archive" => {
            let archived = flag(command.get("archived"))?;
            let now = number(command.get("now"))?;
            let old = number(room.get("archivedAt")).ok();
            let next = chat_room::archive(kind, archived, old, now)?;
            put(
                &mut patch,
                "archivedAt",
                next.map_or(Value::Null, Value::Number),
            );
        }
        "wake" => {
            let setting = wake_setting(command.get("mode"))?;
            let next = chat_room::wake(kind, setting)?;
            put(&mut patch, "wake", next.map_or(Value::Null, wake_value));
        }
        "visibility" => {
            let public = flag(command.get("public"))?;
            let next = chat_room::visibility(kind, public)?;
            put(
                &mut patch,
                "visibility",
                if next { string("public") } else { Value::Null },
            );
        }
        "read" => {
            let before = number(room.get("userReadAt")).unwrap_or_default();
            let at = signed_bound(command.get("at"))?;
            let newest = signed_bound(command.get("newest"))?;
            if let Some(cursor) = chat_room::advance_cursor(before, at, newest) {
                put(&mut patch, "userReadAt", Value::Number(cursor));
            }
        }
        _ => return Err(Invalid::Request.into()),
    }
    Ok(Value::Object(patch))
}

fn edit(patch: &mut Object, command: &Object, kind: Kind<'_>) -> Result<()> {
    // A topic on a DM refuses the whole operation, even if it includes a valid name.
    let topic = optional_text(command.get("topic"))?
        .map(|topic| chat_room::topic_for(kind, topic))
        .transpose()?;
    if let Some(name) = optional_text(command.get("name"))? {
        put(patch, "name", units(chat_room::name_for(kind, name)?));
    }
    if let Some(topic) = topic {
        put(patch, "topic", removable_text(topic));
    }
    Ok(())
}

fn wake_setting(value: Option<&Value>) -> std::result::Result<Wake, Invalid> {
    let value = text(value)?;
    if equal(value, "all") {
        Ok(Wake::All)
    } else if equal(value, "mentions") {
        Ok(Wake::Mentions)
    } else if equal(value, "default") {
        Ok(Wake::Default)
    } else {
        Err(Invalid::Request)
    }
}

fn wake_value(setting: Wake) -> Value {
    match setting {
        Wake::All => string("all"),
        Wake::Mentions => string("mentions"),
        Wake::Default => Value::Null,
    }
}

fn removable_text(value: &[u16]) -> Value {
    if value.is_empty() {
        Value::Null
    } else {
        units(value)
    }
}

pub(super) fn roster(action: &str, command: &Object) -> Result<Value> {
    if action == "initialMembers" {
        chat_room::check_initial_members(count(command.get("count"))?)?;
        return Ok(Value::Null);
    }
    let room = object(command.get("room"))?;
    let dm = participants(room)?;
    let kind = kind(&dm);
    let member = text(command.get("member"))?;
    let next = match action {
        "join" => chat_room::join(
            kind,
            Join {
                member,
                coordinator: flag(command.get("coordinator"))?,
                existing: flag(command.get("existing"))?,
                archived: flag(command.get("archived"))?,
                member_count: count(command.get("count"))?,
            },
        )?,
        "depart" => chat_room::depart(kind, member),
        "replace" => chat_room::replace(kind, member, text(command.get("successor"))?),
        _ => return Err(Invalid::Request.into()),
    };
    Ok(next.map_or(Value::Null, |next| list(&next)))
}

fn count(value: Option<&Value>) -> std::result::Result<usize, Invalid> {
    let value = number(value)?;
    if value.is_finite() && value >= 0.0 && value.fract() == 0.0 && value <= f64::from(u32::MAX) {
        Ok(value as usize)
    } else {
        Err(Invalid::Request)
    }
}
