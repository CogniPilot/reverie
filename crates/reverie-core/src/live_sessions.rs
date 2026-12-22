//! Own live session registration slots and their observable insertion order.
use std::{
    collections::{BTreeMap, HashMap},
    ops::Bound::{Excluded, Unbounded},
};

type Id = Vec<u16>;

#[derive(Default)]
pub struct LiveSessions {
    indices: HashMap<Id, u32>,
    entries: BTreeMap<u32, Id>,
    sequence: u32,
}

impl LiveSessions {
    pub fn count(&self) -> usize {
        self.entries.len()
    }

    pub fn get(&self, id: &[u16]) -> Option<u32> {
        self.indices.get(id).copied()
    }

    pub fn register(&mut self, id: Id) -> Option<u32> {
        if let Some(slot) = self.get(&id) {
            return Some(slot);
        }
        let slot = self.sequence.checked_add(1)?;
        self.sequence = slot;
        self.indices.insert(id.clone(), slot);
        self.entries.insert(slot, id);
        Some(slot)
    }

    pub fn remove(&mut self, id: &[u16]) -> Option<u32> {
        let slot = self.indices.remove(id)?;
        self.entries.remove(&slot);
        Some(slot)
    }

    /// A deleted row does not move an iterator's position. Reinsertions follow
    /// remaining rows, even if an older iterator already saw that key.
    pub fn next(&self, after: u32) -> Option<(u32, &[u16])> {
        self.entries
            .range((Excluded(after), Unbounded))
            .next()
            .map(|(&slot, id)| (slot, id.as_slice()))
    }

    pub fn clear(&mut self) {
        self.indices.clear();
        self.entries.clear();
    }
}
