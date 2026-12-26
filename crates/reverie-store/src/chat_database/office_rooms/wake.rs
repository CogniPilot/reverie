//! A native terminal wake retains the source's committed permission and current room scope.
use super::{
    Error,
    agent_messages::AgentRoom,
    named_record,
    pages::{Authors, NoticeAudience, Row, armed},
    proof::selected_message,
    read_catalog,
};
use crate::chat_pending_delivery::{NATIVE_POST, Receipt, State, Store};
use reverie_contracts::js_json::Value;
use reverie_core::office_access::employee::Caller;
use rusqlite::Connection;
use std::{collections::HashMap, io, path::Path};

const BATCH: usize = 20;

pub struct NativeWakeBatch<'a> {
    caller: &'a Caller,
    ids: Vec<String>,
}

impl<'a> NativeWakeBatch<'a> {
    pub fn prepare(root: &Path, caller: &'a Caller, at: u64) -> Result<Option<Self>, Error> {
        let entries = pending(root, caller)?;
        let ids = eligible(
            root,
            caller,
            at,
            entries
                .iter()
                .filter(|receipt| receipt.state == State::Queued),
        )?;
        Ok((!ids.is_empty()).then_some(Self { caller, ids }))
    }

    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// A pull read, deletion, permission change or newer quiet mode can
    /// withdraw the original batch before the next terminal effect.
    pub fn still_claimed(&self, root: &Path, at: u64) -> Result<bool, Error> {
        let entries = pending(root, self.caller)?;
        let claimed = entries
            .iter()
            .filter(|receipt| receipt.state == State::Uncertain && self.ids.contains(&receipt.id));
        Ok(eligible(root, self.caller, at, claimed)?.len() == self.ids.len())
    }
}

fn pending(root: &Path, caller: &Caller) -> Result<Vec<Receipt>, Error> {
    Store::pending_for(&root.join("chat-pending-delivery.db"), caller.session())
        .map_err(|error| io::Error::other(error).into())
}

fn eligible<'a>(
    root: &Path,
    caller: &Caller,
    at: u64,
    entries: impl Iterator<Item = &'a Receipt>,
) -> Result<Vec<String>, Error> {
    let mut entries = entries
        .filter(|receipt| receipt.id.starts_with(NATIVE_POST))
        .peekable();
    if entries.peek().is_none() {
        return Ok(Vec::new());
    }
    read_catalog(root, Vec::new(), |db| {
        let mut policy = Policy::new(db, root, caller, at)?;
        let mut ids = Vec::new();
        for receipt in entries {
            if !policy.allows(receipt)? {
                continue;
            }
            ids.push(receipt.id.clone());
            if ids.len() == BATCH {
                break;
            }
        }
        Ok(ids)
    })
}

struct Policy<'a> {
    db: &'a Connection,
    caller: &'a Caller,
    audience: NoticeAudience<'a>,
    authors: Authors<'a>,
    session: Vec<u16>,
    admitted: HashMap<String, Option<bool>>,
}

impl<'a> Policy<'a> {
    fn new(db: &'a Connection, root: &'a Path, caller: &'a Caller, at: u64) -> Result<Self, Error> {
        Ok(Self {
            db,
            caller,
            audience: NoticeAudience::read(root, caller, at)?,
            authors: Authors::new(root, true),
            session: caller.session().encode_utf16().collect(),
            admitted: HashMap::new(),
        })
    }

    fn allows(&mut self, receipt: &Receipt) -> Result<bool, Error> {
        let Some(unique) = self.room(&receipt.room_id)? else {
            return Ok(false);
        };
        let Some(raw) = selected_message(self.db, &receipt.room_id, &receipt.message_id)? else {
            return Ok(false);
        };
        let row = Row::from_raw(
            &receipt.room_id,
            &receipt.message_id,
            Some(receipt.at),
            &raw,
        )?;
        if !armed(&row, &self.session) {
            return Ok(false);
        }
        let owner =
            matches!(row.body().get("from"), Some(Value::Object(from)) if self.authors.owner(from));
        self.audience.alert(&row, unique, Some(owner))
    }

    fn room(&mut self, id: &str) -> Result<Option<bool>, Error> {
        if let Some(existing) = self.admitted.get(id) {
            return Ok(*existing);
        }
        let room = named_record(self.db, id)?
            .map(|(_, json)| serde_json::from_str::<AgentRoom>(&json))
            .transpose()?;
        let allowed = room
            .filter(|room| {
                room.admits(self.caller, id) && room.receives_pane_chat(self.caller.session())
            })
            .map(|room| self.audience.unique_name(&room));
        self.admitted.insert(id.to_owned(), allowed);
        Ok(allowed)
    }
}
