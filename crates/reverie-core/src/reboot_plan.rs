//! Own pending and claimed entries of the Office's current reboot offer.
pub mod rebuild;

use indexmap::IndexMap;
use std::{collections::HashMap, sync::Arc};

const TTL_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
type Id = Vec<u16>;
type Owner = Option<Vec<u16>>;

struct Held<T> {
    entry: T,
    flight: Arc<()>,
}

pub struct Flight {
    owner: Owner,
    identity: Arc<()>,
}

pub struct Plan<T> {
    pending: IndexMap<Id, T>,
    held: IndexMap<Id, Held<T>>,
    spending: HashMap<Owner, Arc<()>>,
    built_at: f64,
    revision: u64,
}

impl<T> Default for Plan<T> {
    fn default() -> Self {
        Self {
            pending: IndexMap::new(),
            held: IndexMap::new(),
            spending: HashMap::new(),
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

    pub fn take(
        &mut self,
        flight: &Flight,
        ids: Vec<Id>,
        eligible: impl Fn(&T) -> bool,
    ) -> Vec<&T> {
        if !self.owns(flight) {
            return Vec::new();
        }
        let mut taken = Vec::new();
        for id in ids {
            if self.pending.get(&id).is_some_and(&eligible)
                && let Some(entry) = self.pending.shift_remove(&id)
            {
                self.held.insert(
                    id.clone(),
                    Held {
                        entry,
                        flight: Arc::clone(&flight.identity),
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

    pub fn current(&self, flight: &Flight, id: &[u16]) -> bool {
        self.claimed_entry(flight, id).is_some()
    }

    pub fn claimed_entry(&self, flight: &Flight, id: &[u16]) -> Option<&T> {
        if !self.owns(flight) {
            return None;
        }
        self.held
            .get(id)
            .filter(|held| Arc::ptr_eq(&flight.identity, &held.flight))
            .map(|held| &held.entry)
    }

    pub fn consume(&mut self, flight: &Flight, id: &[u16]) -> Option<T> {
        if !self.current(flight, id) {
            return None;
        }
        let removed = self.held.shift_remove(id)?;
        self.advance();
        Some(removed.entry)
    }

    pub fn finish(&mut self, flight: &Flight, now: f64) -> Vec<T> {
        if !self.owns(flight) {
            return Vec::new();
        }
        self.spending.remove(&flight.owner);
        let ids: Vec<_> = self
            .held
            .iter()
            .filter(|(_, held)| Arc::ptr_eq(&flight.identity, &held.flight))
            .map(|(id, _)| id.clone())
            .collect();
        let mut removed = Vec::new();
        let mut requeued = false;
        for id in ids {
            let Some(held) = self.held.shift_remove(&id) else {
                continue;
            };
            removed.extend(self.pending.insert(id, held.entry));
            requeued = true;
        }
        if requeued && self.built_at == 0.0 {
            self.built_at = now;
        }
        if requeued {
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
        if self.pending.is_empty() && self.held.is_empty() {
            self.built_at = 0.0;
        }
        if !removed.is_empty() {
            self.advance();
        }
        removed
    }

    pub fn begin(&mut self, owner: Owner) -> Option<Flight> {
        let std::collections::hash_map::Entry::Vacant(slot) = self.spending.entry(owner.clone())
        else {
            return None;
        };
        let identity = Arc::new(());
        slot.insert(Arc::clone(&identity));
        Some(Flight { owner, identity })
    }

    fn owns(&self, flight: &Flight) -> bool {
        self.spending
            .get(&flight.owner)
            .is_some_and(|identity| Arc::ptr_eq(identity, &flight.identity))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> Id {
        value.encode_utf16().collect()
    }

    #[test]
    fn settlement_reoffers_only_unconsumed_entries_of_the_original_flight() {
        let mut plan = Plan::default();
        plan.replace(
            vec![(id("rebuild"), 1), (id("retry"), 2), (id("dismiss"), 3)],
            1.0,
        );
        let flight = plan.begin(Some(id("admin"))).unwrap();
        let other = plan.begin(Some(id("owner"))).unwrap();
        assert_eq!(
            plan.take(
                &flight,
                vec![id("rebuild"), id("retry"), id("dismiss")],
                |_| true
            ),
            [&1, &2, &3]
        );
        assert!(!plan.current(&other, &id("retry")));
        assert!(plan.claimed_entry(&other, &id("retry")).is_none());
        assert_eq!(plan.claimed_entry(&flight, &id("retry")), Some(&2));
        assert!(plan.consume(&other, &id("retry")).is_none());
        assert_eq!(plan.consume(&flight, &id("rebuild")), Some(1));
        assert_eq!(plan.dismiss(vec![id("dismiss")]), vec![3]);
        assert!(!plan.current(&flight, &id("dismiss")));
        assert!(plan.claimed_entry(&flight, &id("dismiss")).is_none());
        assert!(plan.finish(&flight, 2.0).is_empty());
        assert_eq!(
            plan.rows(false).map(|(_, item)| *item).collect::<Vec<_>>(),
            [2]
        );
    }

    #[test]
    fn an_old_or_foreign_flight_cannot_take_or_release_a_replacement() {
        let mut plan = Plan::default();
        let owner = Some(id("owner"));
        let old = plan.begin(owner.clone()).unwrap();
        assert!(plan.begin(owner.clone()).is_none());
        plan.reset();
        plan.replace(vec![(id("same"), 2)], 1.0);
        let current = plan.begin(owner.clone()).unwrap();
        let foreign = Plan::<usize>::default().begin(owner.clone()).unwrap();
        assert!(plan.take(&old, vec![id("same")], |_| true).is_empty());
        assert!(plan.take(&foreign, vec![id("same")], |_| true).is_empty());
        assert_eq!(plan.take(&current, vec![id("same")], |_| true), [&2]);
        assert!(plan.finish(&old, 2.0).is_empty());
        assert!(plan.consume(&old, &id("same")).is_none());
        assert!(plan.current(&current, &id("same")));
        assert!(plan.begin(owner).is_none());
    }

    #[test]
    fn finishing_an_expired_flight_does_not_revive_the_offer() {
        let mut plan = Plan::default();
        plan.replace(vec![(id("one"), 1), (id("two"), 2)], 1.0);
        let flight = plan.begin(None).unwrap();
        assert_eq!(
            plan.take(&flight, vec![id("one"), id("two")], |_| true),
            [&1, &2]
        );
        assert_eq!(plan.dismiss(vec![id("one")]), vec![1]);
        assert_eq!(plan.expire(TTL_MS + 2.0), vec![2]);
        assert!(!plan.current(&flight, &id("two")));
        assert!(plan.finish(&flight, TTL_MS + 3.0).is_empty());
        assert_eq!(plan.rows(true).count(), 0);
        assert!(plan.begin(None).is_some());
    }
}
