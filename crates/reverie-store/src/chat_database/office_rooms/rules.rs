//! Select the current standing rules in the calling employee's chat scope.
use super::{
    Error,
    agent_messages::AgentRoom,
    pages::{Row, pinned_rows, recent_window},
    proof::revision,
    read_catalog, visit_rooms,
};
use crate::owner_account::office_identity::read_company;
use reverie_contracts::js_json::{self, Value};
use reverie_core::{
    chat_window::Sender,
    office_access::employee::Caller,
    orientation::{MAX_RULES_READ, RulesSource, rules_room_name, valid_rules_room_id},
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub struct RulesObservation {
    caller: Caller,
    selection: Selection,
}

#[derive(PartialEq, Eq)]
struct Selection {
    room: String,
    room_revision: [u8; 32],
    witness: [u8; 32],
    source: RulesSource,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RulesHint {
    rules_room_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    rules_read_limit: Option<u32>,
}

impl RulesObservation {
    pub fn read(root: &Path, caller: &Caller) -> Option<Self> {
        if !enabled(root, caller) {
            return None;
        }
        let selection = read_catalog(root, None, |db| select(db, caller)).ok()??;
        Some(Self {
            caller: caller.clone(),
            selection,
        })
    }

    /// Confirm the rule and the employee's chat scope immediately before returning it.
    pub fn finish(self, root: &Path) -> Option<String> {
        let line = self.hint().line()?;
        let mut proof = super::ChatProof::default();
        proof.rules(self);
        proof.current(root).then_some(line)
    }

    pub(crate) fn hint(&self) -> RulesHint {
        RulesHint {
            rules_room_id: self.selection.room.clone(),
            rules_read_limit: match self.selection.source {
                RulesSource::Pinned => None,
                RulesSource::Recent(limit) => Some(limit),
            },
        }
    }

    pub(super) fn enabled(&self, root: &Path) -> bool {
        enabled(root, &self.caller)
    }

    pub(super) fn matches(&self, db: &Connection) -> Result<bool, Error> {
        Ok(select(db, &self.caller)?.as_ref() == Some(&self.selection))
    }
}

impl RulesHint {
    pub(crate) fn line(&self) -> Option<String> {
        let (label, source) = self
            .rules_read_limit
            .map_or(("Read the pinned rules", RulesSource::Pinned), |limit| {
                ("Read the recent rules", RulesSource::Recent(limit))
            });
        let command = source.exact_command(&self.rules_room_id)?;
        Some(format!("{label} with `{command}`."))
    }
}

#[derive(Deserialize)]
struct Company {
    #[serde(default)]
    settings: Vec<Settings>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    owner: Option<String>,
    rules_reminder: Option<bool>,
}

fn enabled(root: &Path, caller: &Caller) -> bool {
    let Ok(company) = read_company::<Company>(root) else {
        return false;
    };
    let Some(company) = company else {
        return true;
    };
    let mut scoped = company
        .settings
        .iter()
        .filter(|row| row.owner.as_deref() == caller.owner());
    let first = scoped.next();
    scoped.next().is_none() && first.and_then(|row| row.rules_reminder) != Some(false)
}

fn select(db: &Connection, caller: &Caller) -> Result<Option<Selection>, Error> {
    let mut selected = None;
    let mut ambiguous = false;
    visit_rooms(db, |id, _, raw| {
        let room: AgentRoom = serde_json::from_str(raw)?;
        if !ambiguous && eligible(&room, caller, id) {
            ambiguous = selected.replace((id.to_owned(), revision(raw))).is_some();
        }
        Ok(())
    })?;
    let Some((room, room_revision)) = selected.filter(|_| !ambiguous) else {
        return Ok(None);
    };
    Ok(content(db, &room)?.map(|(source, witness)| Selection {
        room,
        room_revision,
        witness,
        source,
    }))
}

fn eligible(room: &AgentRoom, caller: &Caller, id: &str) -> bool {
    room.active()
        && !room.is_dm()
        && room.admits(caller, id)
        && valid_rules_room_id(id)
        && matches!(
            room.name.as_deref().and_then(|name| js_json::parse(name.get(), 1).ok()),
            Some(Value::String(name)) if rules_room_name(&name)
        )
}

fn content(db: &Connection, room: &str) -> Result<Option<(RulesSource, [u8; 32])>, Error> {
    let pins = pinned_rows(db, room, -1.0)?;
    if let Some(pin) = pins.iter().find(|row| standing_rule(row)) {
        return Ok(Some((RulesSource::Pinned, pin.digest())));
    }
    let rows = recent_window(db, room, MAX_RULES_READ)?;
    let limit = rows.len().try_into().unwrap_or(MAX_RULES_READ);
    Ok(rows
        .iter()
        .find(|row| standing_rule(row))
        .map(|row| (RulesSource::Recent(limit), row.digest())))
}

fn standing_rule(row: &Row) -> bool {
    row.at > 0.0
        && !row.deleted()
        && !matches!(row.view().sender, Sender::System)
        && matches!(row.body().get("to"), Some(Value::String(audience)) if audience.iter().copied().eq("all".encode_utf16()))
}
