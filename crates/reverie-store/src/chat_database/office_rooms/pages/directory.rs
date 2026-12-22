use super::{
    super::{
        ChatProof, Error,
        agent_messages::AgentRoom,
        proof::{revision, selected_message},
        read_catalog, visit_rooms,
    },
    members, message,
};
use crate::owner_account::office_identity::primary_profile;
use reverie_core::office_access::employee::Caller;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::path::Path;

pub struct AgentDirectory {
    data: Directory,
    proof: ChatProof,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Directory {
    #[serde(rename = "self")]
    session: String,
    last_delivery: Option<()>,
    owner_names: Vec<Box<RawValue>>,
    features: Features,
    rooms: Vec<Box<RawValue>>,
}

#[derive(Serialize)]
struct Features {
    unread: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    name: Box<RawValue>,
    kind: Option<String>,
    dm: Option<Vec<String>>,
    topic: Option<Box<RawValue>>,
    archived_at: Option<f64>,
    visibility: Option<String>,
}

#[derive(Serialize)]
struct Listed<'a> {
    id: &'a str,
    #[serde(flatten)]
    details: Details,
    members: Vec<super::Member<'a>>,
}

pub fn agent_directory(
    root: &Path,
    caller: &Caller,
    member: Option<&str>,
    reply_to: Option<&str>,
) -> Result<AgentDirectory, Error> {
    let mut proof = ChatProof::default();
    let rooms = read_catalog(root, Vec::new(), |db| {
        let mut rooms = Vec::new();
        visit_rooms(db, |id, _, raw| {
            let room: AgentRoom = serde_json::from_str(raw)?;
            if !room.admits(caller, id) || !listed(&room, member, caller.session()) {
                return Ok(());
            }
            if !visible_reply(db, id, reply_to, &mut proof)? {
                return Ok(());
            }
            let details: Details = serde_json::from_str(raw)?;
            if !message::is_string(&details.name) {
                return Err(Error::Refused("Invalid Office room name".into()));
            }
            rooms.push(serde_json::value::to_raw_value(&Listed {
                id,
                details,
                members: members(&room)?,
            })?);
            proof.room(id, raw);
            Ok(())
        })?;
        Ok(rooms)
    })?;
    let name = primary_profile(root).ok().and_then(|profile| profile.name);
    let owner_names = name
        .as_deref()
        .map(message::name)
        .transpose()?
        .into_iter()
        .collect();
    Ok(AgentDirectory {
        data: Directory {
            session: caller.session().to_owned(),
            last_delivery: None,
            owner_names,
            features: Features { unread: true },
            rooms,
        },
        proof,
    })
}

fn visible_reply(
    db: &Connection,
    room: &str,
    target: Option<&str>,
    proof: &mut ChatProof,
) -> Result<bool, Error> {
    let Some(target) = target else {
        return Ok(true);
    };
    let Some(message) = selected_message(db, room, target)? else {
        return Ok(false);
    };
    let row = message::Row::from_raw(room, target, None, &message)?;
    if row.deleted() {
        return Ok(false);
    }
    proof.message(room, target, revision(&message));
    Ok(true)
}

fn listed(room: &AgentRoom, member: Option<&str>, caller: &str) -> bool {
    match member {
        None => true,
        Some("self") => room.members.iter().any(|row| row.session_id == caller),
        Some(id) => room.members.iter().any(|row| row.session_id == id),
    }
}

impl AgentDirectory {
    pub fn finish(self, root: &Path) -> Result<Option<Box<RawValue>>, Error> {
        if self.proof.current(root) {
            Ok(Some(serde_json::value::to_raw_value(&self.data)?))
        } else {
            Ok(None)
        }
    }
}
