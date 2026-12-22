//! Per-session connection admission for browser terminal streams.
use std::collections::HashMap;

const PER_SESSION_LIMIT: usize = 5;

#[derive(Default)]
pub struct Registry {
    by_session: HashMap<Vec<u16>, Vec<Connection>>,
    last_id: u64,
}

struct Connection {
    id: u64,
    client: Option<Vec<u16>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Admission {
    pub id: u64,
    pub replaced: Option<u64>,
}

impl Registry {
    /// A reconnect reuses the old slot. An anonymous client always needs a new slot.
    pub fn register(&mut self, session: Vec<u16>, client: Option<Vec<u16>>) -> Option<Admission> {
        let id = self.last_id.checked_add(1)?;
        let client = client.filter(|value| !value.is_empty());
        let entries = self.by_session.entry(session).or_default();
        let existing = client.as_ref().and_then(|client| {
            entries
                .iter_mut()
                .find(|entry| entry.client.as_ref() == Some(client))
        });
        let replaced = if let Some(existing) = existing {
            Some(std::mem::replace(&mut existing.id, id))
        } else {
            if entries.len() >= PER_SESSION_LIMIT {
                return None;
            }
            entries.push(Connection { id, client });
            None
        };
        self.last_id = id;
        Some(Admission { id, replaced })
    }

    /// A late close only removes the connection that actually closed.
    pub fn unregister(&mut self, session: &[u16], id: u64) {
        if let Some(entries) = self.by_session.get_mut(session) {
            entries.retain(|entry| entry.id != id);
            if entries.is_empty() {
                self.by_session.remove(session);
            }
        }
    }

    pub fn count(&self, session: &[u16]) -> usize {
        self.by_session.get(session).map_or(0, Vec::len)
    }
}

#[cfg(test)]
mod tests;
