//! The primary owner's existing direct conversations and cleared history.
use super::{Error, Record, decode_members};
use reverie_contracts::js_json::{self, Value};
use reverie_core::{chat_room::MAX_DM_PARTICIPANTS, chat_window::owner_history_after};
use serde_json::value::{RawValue, to_raw_value};
use std::collections::HashSet;

const USER: &str = "user";

pub(super) struct Direct {
    pub(super) participants: Vec<String>,
    pub(super) after: f64,
}

impl Direct {
    pub(super) fn read(record: &Record) -> Option<Self> {
        let participants: Vec<String> = serde_json::from_str(record.dm.as_deref()?.get()).ok()?;
        let distinct: HashSet<_> = participants.iter().map(String::as_str).collect();
        if !(2..=MAX_DM_PARTICIPANTS).contains(&participants.len())
            || distinct.len() != participants.len()
            || distinct.contains("")
            || !distinct.contains(USER)
        {
            return None;
        }
        Some(Self {
            participants,
            after: history_after(record.owner_history_after.as_deref()),
        })
    }

    pub(super) fn label(&self, members: Option<&RawValue>) -> Result<Box<RawValue>, Error> {
        let [_, _] = self.participants.as_slice() else {
            return Ok(to_raw_value("Group message")?);
        };
        let peer = self.participants.iter().find(|id| id.as_str() != USER);
        let members = members.map(decode_members).transpose()?.unwrap_or_default();
        let name = members
            .into_iter()
            .find(|member| Some(&member.session_id) == peer)
            .and_then(|member| member.name)
            .filter(|raw| matches!(js_json::parse(raw.get(), 1), Ok(Value::String(name)) if !name.is_empty()));
        Ok(name.map_or_else(|| to_raw_value("Direct message"), Ok)?)
    }
}

fn history_after(raw: Option<&RawValue>) -> f64 {
    let Some(Value::Object(history)) = raw.and_then(|raw| js_json::parse(raw.get(), 8).ok()) else {
        return -1.0;
    };
    let previous = match history.get("owner") {
        Some(Value::Number(after)) => Some(*after),
        _ => None,
    };
    owner_history_after(previous, None).unwrap_or(-1.0)
}
