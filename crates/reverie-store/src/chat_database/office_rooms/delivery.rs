//! Read the current worker's durable delivery queue without changing it.
use super::{ChatProof, Error, agent_messages::AgentRoom, named_record, read_catalog};
use crate::chat_pending_delivery::{NATIVE_POST, Receipt, State, Store};
use reverie_contracts::chat_delivery_status::{Pointer, Status};
use reverie_core::office_access::employee::Caller;
use rusqlite::{Connection, params};
use serde_json::value::RawValue;
use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
};

pub struct AgentDeliveryStatus {
    data: Status,
    proof: ChatProof,
}

pub(crate) fn retain_committed_deliveries(
    root: &Path,
    entries: &mut Vec<Receipt>,
) -> Result<(), Error> {
    let committed = read_catalog(root, HashSet::new(), |db| committed_deliveries(db, entries))?;
    entries.retain(|entry| {
        !entry.id.starts_with(NATIVE_POST) || committed.contains(entry.id.as_str())
    });
    Ok(())
}

pub(crate) fn committed_deliveries(
    db: &Connection,
    entries: &[Receipt],
) -> Result<HashSet<String>, Error> {
    let mut rooms = HashMap::new();
    let mut visible = HashSet::new();
    let mut source = db.prepare_cached(
        "SELECT 1 FROM messages WHERE room_id=?1 AND id=?2
         AND COALESCE(json_extract(data, '$.deleted'), 0) = 0
         AND (json_extract(data, '$.to') = 'all'
              OR EXISTS (SELECT 1 FROM json_each(data, '$.to') WHERE value=?3))
         AND (json_extract(data, '$.from.kind') != 'agent'
              OR json_extract(data, '$.from.sessionId') != ?3)",
    )?;
    for entry in entries
        .iter()
        .filter(|entry| entry.id.starts_with(NATIVE_POST))
    {
        let room = match rooms.entry(entry.room_id.as_str()) {
            std::collections::hash_map::Entry::Occupied(item) => item.into_mut(),
            std::collections::hash_map::Entry::Vacant(item) => item.insert(
                named_record(db, &entry.room_id)?
                    .map(|(_, raw)| serde_json::from_str::<AgentRoom>(&raw))
                    .transpose()?,
            ),
        };
        if room
            .as_ref()
            .is_some_and(|room| room.receives_pane_chat(&entry.session_id))
            && source.exists(params![entry.room_id, entry.message_id, entry.session_id])?
        {
            visible.insert(entry.id.clone());
        }
    }
    Ok(visible)
}

pub fn agent_delivery_status(root: &Path, caller: &Caller) -> Result<AgentDeliveryStatus, Error> {
    let entries = Store::pending_for(&root.join("chat-pending-delivery.db"), caller.session())
        .map_err(io::Error::other)?;
    let pending = entries
        .iter()
        .filter(|entry| entry.state == State::Queued)
        .count();
    let blocked = pending < entries.len();
    let mut proof = ChatProof::default();
    let visible = if blocked
        || entries
            .iter()
            .any(|entry| entry.id.starts_with(NATIVE_POST))
    {
        read_catalog(root, Visible::default(), |db| {
            visible_entries(db, caller, &entries, &mut proof)
        })?
    } else {
        Visible::default()
    };
    Ok(AgentDeliveryStatus {
        data: Status {
            blocked,
            pending,
            held: visible.held,
            queued_sources: visible.queued,
            delivery_wait: None,
        },
        proof,
    })
}

#[derive(Default)]
struct Visible {
    held: Vec<Pointer>,
    queued: Vec<Pointer>,
}

fn visible_entries(
    db: &Connection,
    caller: &Caller,
    entries: &[Receipt],
    proof: &mut ChatProof,
) -> Result<Visible, Error> {
    let mut membership = HashMap::new();
    let mut seen = HashSet::new();
    let mut visible = Visible::default();
    for entry in entries {
        let target = match entry.state {
            State::Uncertain => &mut visible.held,
            State::Queued if entry.id.starts_with(NATIVE_POST) && visible.queued.len() < 20 => {
                &mut visible.queued
            }
            State::Queued => continue,
        };
        let room = entry.room_id.as_str();
        let allowed = match membership.entry(room) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                *entry.insert(admitted_room(db, caller, room, proof)?)
            }
        };
        let message = entry.message_id.as_str();
        if allowed && seen.insert((room, message, entry.state.as_str())) {
            target.push(Pointer {
                room_id: room.to_owned(),
                message_id: message.to_owned(),
            });
        }
    }
    Ok(visible)
}

fn admitted_room(
    db: &Connection,
    caller: &Caller,
    room: &str,
    proof: &mut ChatProof,
) -> Result<bool, Error> {
    let Some((_, raw)) = named_record(db, room)? else {
        return Ok(false);
    };
    let record = serde_json::from_str::<AgentRoom>(&raw)?;
    if !record.active() || !record.admits(caller, room) {
        return Ok(false);
    }
    proof.room(room, &raw);
    Ok(true)
}

impl AgentDeliveryStatus {
    pub fn finish(
        self,
        root: &Path,
        worker_current: impl FnOnce() -> bool,
    ) -> Result<Option<Box<RawValue>>, Error> {
        let wire = serde_json::value::to_raw_value(&self.data)?;
        Ok((self.proof.current(root) && worker_current()).then_some(wire))
    }
}
