use super::{INVALID, Result};
use clap::Subcommand;
use reverie_contracts::js_json;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

#[derive(Subcommand)]
pub(super) enum Action {
    /// List invited login names, roles, status, grants and available channels.
    List,
}

#[derive(Deserialize)]
struct Reply {
    success: bool,
    data: Roster,
}

#[derive(Deserialize, Serialize)]
struct Roster {
    #[serde(rename = "self")]
    who: super::Person,
    people: Vec<Person>,
    rooms: Vec<Room>,
}

#[derive(Deserialize, Serialize)]
struct Person {
    id: String,
    username: String,
    name: Box<RawValue>,
    role: String,
    disabled: bool,
    rooms: Vec<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Room {
    id: String,
    name: Box<RawValue>,
}

pub(super) fn report(raw: &str) -> Result<(String, String)> {
    let Reply {
        success: true,
        data,
    } = serde_json::from_str(raw).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    let mut lines = vec![format!("Signed in as {:?}.", data.who.username)];
    if data.people.is_empty() {
        lines.push("No invited human accounts.".into());
    }
    for person in &data.people {
        let name = display_name(&person.name)?;
        let state = if person.disabled { " · disabled" } else { "" };
        let grants = person.rooms.len();
        lines.push(format!(
            "{name:?} ({:?}) · {:?} · {grants} room grants{state}",
            person.username, person.role
        ));
    }
    if !data.rooms.is_empty() {
        lines.push("Eligible channels".into());
        for room in &data.rooms {
            lines.push(format!("{:?} ({:?})", display_name(&room.name)?, room.id));
        }
    }
    Ok((
        serde_json::to_string(&data).map_err(|_| INVALID)?,
        lines.join("\n"),
    ))
}

fn display_name(raw: &RawValue) -> Result<String> {
    match js_json::parse(raw.get(), 1).map_err(|_| INVALID)? {
        js_json::Value::String(name) => Ok(String::from_utf16_lossy(&name)),
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roster_output_preserves_javascript_names_and_excludes_private_fields() {
        let (json, label) = report(r#"{
            "success":true,"data":{
                "self":{"id":"owner","username":"owner","name":"Owner","role":"owner"},
                "people":[{"id":"guest","username":"guest","name":"Guest\ud800\n","role":"limited","rooms":["room"],"disabled":true,"readAt":{"room":123},"password":"secret"}],
                "rooms":[{"id":"room","name":"Room\udfff"}]
            }
        }"#).unwrap();
        assert!(
            json.contains(r#""name":"Guest\ud800\n""#) && json.contains(r#""name":"Room\udfff""#)
        );
        assert!(!json.contains("secret") && !json.contains("readAt"));
        assert!(label.contains("1 room grants · disabled"));
        assert!(label.contains(r#""Guest�\n""#));
    }
}
