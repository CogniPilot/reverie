//! Own pending and claimed entries of the Office's current reboot offer.
use indexmap::IndexMap;
use std::collections::HashSet;

const TTL_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
type Id = Vec<u16>;
type Owner = Option<Vec<u16>>;

struct Held<T> {
    entry: T,
    spender: Owner,
}

pub struct Plan<T> {
    pending: IndexMap<Id, T>,
    held: IndexMap<Id, Held<T>>,
    spending: HashSet<Owner>,
    built_at: f64,
    revision: u64,
}

impl<T> Default for Plan<T> {
    fn default() -> Self {
        Self {
            pending: IndexMap::new(),
            held: IndexMap::new(),
            spending: HashSet::new(),
            built_at: 0.0,
            revision: 0,
        }
    }
}

impl<T> Plan<T> {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn rows(&self, include_held: bool) -> impl Iterator<Item = (&Id, &T)> {
        self.pending.iter().chain(
            self.held
                .iter()
                .filter(move |_| include_held)
                .map(|(id, held)| (id, &held.entry)),
        )
    }

    pub fn replace(&mut self, entries: Vec<(Id, T)>, now: f64) -> Vec<T> {
        let mut removed = self.drain();
        if !entries.is_empty() {
            self.built_at = now;
        }
        for (id, entry) in entries {
            removed.extend(self.pending.insert(id, entry));
        }
        removed
    }

    pub fn expire(&mut self, now: f64) -> Vec<T> {
        if self.built_at > 0.0 && now - self.built_at > TTL_MS {
            self.drain()
        } else {
            Vec::new()
        }
    }

    pub fn take(&mut self, ids: Vec<Id>, spender: Owner) -> Vec<&T> {
        let mut taken = Vec::new();
        for id in ids {
            if let Some(entry) = self.pending.shift_remove(&id) {
                self.held.insert(
                    id.clone(),
                    Held {
                        entry,
                        spender: spender.clone(),
                    },
                );
                taken.push(id);
            }
        }
        if !taken.is_empty() {
            self.advance();
        }
        taken
            .into_iter()
            .filter_map(|id| self.held.get(&id).map(|held| &held.entry))
            .collect()
    }

    pub fn release(&mut self, spender: Owner, keep: HashSet<Id>, now: f64) -> Vec<T> {
        let ids: Vec<_> = self
            .held
            .iter()
            .filter(|(_, held)| held.spender == spender)
            .map(|(id, _)| id.clone())
            .collect();
        let mut removed = Vec::new();
        let mut requeued = false;
        for id in ids {
            let Some(held) = self.held.shift_remove(&id) else {
                continue;
            };
            if keep.contains(&id) {
                removed.extend(self.pending.insert(id, held.entry));
                requeued = true;
            } else {
                removed.push(held.entry);
            }
        }
        if requeued && self.built_at == 0.0 {
            self.built_at = now;
        }
        if requeued || !removed.is_empty() {
            self.advance();
        }
        removed
    }

    pub fn dismiss(&mut self, ids: Vec<Id>) -> Vec<T> {
        let mut removed = Vec::new();
        for id in ids {
            removed.extend(self.pending.shift_remove(&id));
            removed.extend(self.held.shift_remove(&id).map(|held| held.entry));
        }
        if self.pending.is_empty() {
            self.built_at = 0.0;
        }
        if !removed.is_empty() {
            self.advance();
        }
        removed
    }

    pub fn begin(&mut self, owner: Owner) -> bool {
        self.spending.insert(owner)
    }

    pub fn end(&mut self, owner: &Owner) {
        self.spending.remove(owner);
    }

    pub fn reset(&mut self) -> Vec<T> {
        self.spending.clear();
        self.drain()
    }

    fn drain(&mut self) -> Vec<T> {
        self.advance();
        self.built_at = 0.0;
        std::mem::take(&mut self.pending)
            .into_values()
            .chain(
                std::mem::take(&mut self.held)
                    .into_values()
                    .map(|held| held.entry),
            )
            .collect()
    }

    fn advance(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}
