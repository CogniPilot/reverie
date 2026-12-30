//! Own pending and claimed entries of the Office's current reboot offer.
pub mod rebuild;

use indexmap::{IndexMap, IndexSet, map::IntoIter};
use std::{collections::HashMap, sync::Arc};

const TTL_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
type Id = Vec<u16>;
type Owner = Option<Vec<u16>>;

struct Held<T> {
    entry: T,
    flight: Arc<()>,
}

/// Group only the original eligible entries, in offer order. The offer
/// survives ordinary claims, but never a reset, replacement or expiry.
pub struct AutomaticPass {
    offer: Arc<()>,
    groups: IntoIter<Owner, IndexSet<Id>>,
}

pub struct Flight {
    owner: Owner,
    offer: Arc<()>,
    allowed: Option<IndexSet<Id>>,
    identity: Arc<()>,
}

impl Flight {
    pub fn owner(&self) -> Option<&[u16]> {
        self.owner.as_deref()
    }
}

/// A visibility check is valid for one exact offer and set of rows.
#[derive(Clone)]
pub struct OfferStamp {
    offer: Arc<()>,
    revision: u64,
}

/// Proof that one row was pending when background recovery started.
/// Other rows can settle independently. Replacement changes the offer
/// identity even when the new record has the same owner and session id.
pub struct PendingRow {
    offer: Arc<()>,
    id: Id,
}

pub struct Plan<T> {
    offer: Arc<()>,
    pending: IndexMap<Id, T>,
    held: IndexMap<Id, Held<T>>,
    spending: HashMap<Owner, Arc<()>>,
    built_at: f64,
    revision: u64,
}

impl<T> Default for Plan<T> {
    fn default() -> Self {
        Self {
            offer: Arc::new(()),
            pending: IndexMap::new(),
            held: IndexMap::new(),
            spending: HashMap::new(),
            built_at: 0.0,
            revision: 0,
        }
    }
}

impl<T> Plan<T> {
    pub fn stamp(&self) -> OfferStamp {
        OfferStamp {
            offer: Arc::clone(&self.offer),
            revision: self.revision,
        }
    }

    pub fn matches_stamp(&self, stamp: &OfferStamp) -> bool {
        Arc::ptr_eq(&self.offer, &stamp.offer) && self.revision == stamp.revision
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn observe_pending(&self, id: Id, matches: impl FnOnce(&T) -> bool) -> Option<PendingRow> {
        matches(self.pending.get(&id)?).then(|| PendingRow {
            offer: Arc::clone(&self.offer),
            id,
        })
    }

    pub fn dismiss_pending(&mut self, row: PendingRow) -> Option<T> {
        if !Arc::ptr_eq(&self.offer, &row.offer) {
            return None;
        }
        let removed = self.pending.shift_remove(&row.id)?;
        self.after_dismissal(true);
        Some(removed)
    }

    pub fn rows(&self, include_held: bool) -> impl Iterator<Item = (&Id, &T)> {
        self.pending.iter().chain(
            self.held
                .iter()
                .filter(move |_| include_held)
                .map(|(id, held)| (id, &held.entry)),
        )
    }

    pub fn selected(&self, ids: Vec<Id>) -> impl Iterator<Item = (&Id, &T)> {
        let allowed: IndexSet<_> = ids.into_iter().collect();
        self.pending
            .iter()
            .filter(move |(id, _)| allowed.contains(*id))
    }

    pub fn automatic_pass(
        &self,
        ids: Vec<Id>,
        eligible: impl Fn(&T) -> bool,
        owner: impl Fn(&T) -> Option<&[u16]>,
    ) -> AutomaticPass {
        let mut grouped: IndexMap<Owner, IndexSet<Id>> = IndexMap::new();
        for (id, entry) in self.selected(ids) {
            if eligible(entry) {
                grouped
                    .entry(owner(entry).map(<[u16]>::to_vec))
                    .or_default()
                    .insert(id.clone());
            }
        }
        AutomaticPass {
            offer: Arc::clone(&self.offer),
            groups: grouped.into_iter(),
        }
    }

    pub fn next_automatic(&mut self, pass: &mut AutomaticPass) -> Option<Flight> {
        if !Arc::ptr_eq(&self.offer, &pass.offer) {
            return None;
        }
        for (owner, mut ids) in &mut pass.groups {
            ids.retain(|id| self.pending.contains_key(id));
            if !ids.is_empty()
                && let Some(flight) = self.reserve(owner, Some(ids))
            {
                return Some(flight);
            }
        }
        None
    }

    pub fn may_take(&self, flight: &Flight, id: &[u16]) -> bool {
        self.owns(flight)
            && Arc::ptr_eq(&self.offer, &flight.offer)
            && flight.allowed.as_ref().is_none_or(|ids| ids.contains(id))
    }

    /// A delayed scan may neither supersede a newer decision nor release an
    /// active restore. A reservation can exist before it takes its first row.
    pub fn install_if_idle(
        &mut self,
        stamp: &OfferStamp,
        entries: Vec<(Id, T)>,
        now: f64,
    ) -> Option<usize> {
        if !self.matches_stamp(stamp) || !self.spending.is_empty() || self.expired(now) {
            return None;
        }
        self.replace(entries, now);
        Some(self.pending.len())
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

    fn expired(&self, now: f64) -> bool {
        self.built_at > 0.0 && now - self.built_at > TTL_MS
    }

    pub fn expire(&mut self, now: f64) -> Vec<T> {
        if self.expired(now) {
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
        let mut taken = Vec::new();
        for id in ids {
            if self.may_take(flight, &id)
                && self.pending.get(&id).is_some_and(&eligible)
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
        self.after_dismissal(!removed.is_empty());
        removed
    }

    fn after_dismissal(&mut self, changed: bool) {
        if self.pending.is_empty() && self.held.is_empty() {
            self.built_at = 0.0;
        }
        if changed {
            self.advance();
        }
    }

    pub fn busy(&self, owner: &Owner) -> bool {
        self.spending.contains_key(owner)
    }

    /// Reserve only the exact rows approved for this request. A manual
    /// claim cannot grow to include the rest of an owner's offer on reuse.
    pub fn begin_selected(&mut self, owner: Owner, ids: &[Id]) -> Option<Flight> {
        self.reserve(owner, Some(ids.iter().cloned().collect()))
    }

    pub fn begin(&mut self, owner: Owner) -> Option<Flight> {
        self.reserve(owner, None)
    }

    fn reserve(&mut self, owner: Owner, allowed: Option<IndexSet<Id>>) -> Option<Flight> {
        let std::collections::hash_map::Entry::Vacant(slot) = self.spending.entry(owner.clone())
        else {
            return None;
        };
        let identity = Arc::new(());
        slot.insert(Arc::clone(&identity));
        Some(Flight {
            owner,
            identity,
            allowed,
            offer: Arc::clone(&self.offer),
        })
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
        self.offer = Arc::new(());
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

    fn sample() -> Plan<(Owner, bool)> {
        let mut plan = Plan::default();
        plan.replace(
            vec![
                (id("one"), (Some(id("same")), true)),
                (id("two"), (None, true)),
                (id("three"), (Some(id("same")), true)),
                (id("manual"), (Some(id("same")), false)),
                (id("hidden"), (Some(id("same")), true)),
            ],
            1.0,
        );
        plan
    }

    fn pass(plan: &Plan<(Owner, bool)>) -> AutomaticPass {
        plan.automatic_pass(
            ["two", "three", "manual", "one", "three"].map(id).to_vec(),
            |entry| entry.1,
            |entry| entry.0.as_deref(),
        )
    }

    #[test]
    fn a_background_completion_cannot_cancel_a_claim_or_a_replacement() {
        let mut plan = sample();
        let first = plan.observe_pending(id("one"), |_| true).unwrap();
        let second = plan.observe_pending(id("two"), |_| true).unwrap();
        let third = plan.observe_pending(id("three"), |_| true).unwrap();
        assert!(plan.observe_pending(id("manual"), |_| false).is_none());
        let flight = plan.begin(None).unwrap();
        assert_eq!(plan.take(&flight, vec![id("one")], |_| true).len(), 1);
        assert!(plan.dismiss_pending(first).is_none());
        assert!(plan.current(&flight, &id("one")));
        assert!(plan.dismiss_pending(second).is_some());
        assert!(plan.dismiss_pending(third).is_some());
        plan.finish(&flight, 2.0);
        let old = plan.observe_pending(id("one"), |_| true).unwrap();
        plan.replace(vec![(id("one"), (Some(id("same")), true))], 3.0);
        assert!(plan.dismiss_pending(old).is_none());
        assert_eq!(plan.rows(true).count(), 1);
    }

    #[test]
    fn automatic_pass_groups_in_offer_order_and_reserves_only_eligible_original_members() {
        let mut plan = sample();
        let mut pass = pass(&plan);
        let first = plan.next_automatic(&mut pass).unwrap();
        assert_eq!(first.owner(), Some(id("same").as_slice()));
        let ids = ["one", "two", "three", "manual", "hidden"].map(id).to_vec();
        assert_eq!(plan.take(&first, ids, |_| true).len(), 2);
        assert!(plan.current(&first, &id("one")));
        assert!(plan.current(&first, &id("three")));
        plan.finish(&first, 2.0);
        let next = plan.next_automatic(&mut pass).unwrap();
        assert_eq!(next.owner(), None);
        assert!(plan.may_take(&next, &id("two")));
        assert!(!plan.may_take(&next, &id("one")));
        plan.finish(&next, 2.0);
        assert!(plan.next_automatic(&mut pass).is_none());
    }

    #[test]
    fn automatic_pass_skips_a_busy_owner_and_a_dismissed_session() {
        let mut plan = sample();
        let mut pass = pass(&plan);
        let manual = plan.begin(Some(id("same"))).unwrap();
        plan.dismiss(vec![id("two")]);
        assert!(plan.next_automatic(&mut pass).is_none());
        assert_eq!(plan.take(&manual, vec![id("one")], |_| true).len(), 1);
    }

    #[test]
    fn a_replaced_or_foreign_offer_cannot_supply_the_next_owner_or_feed_an_old_claim() {
        let mut plan = sample();
        let mut batch = pass(&plan);
        assert!(sample().next_automatic(&mut batch).is_none());
        let held = plan.next_automatic(&mut batch).unwrap();
        let manual = plan.begin(None).unwrap();
        plan.replace(sample().pending.into_iter().collect(), 5.0);
        assert!(plan.take(&held, vec![id("one")], |_| true).is_empty());
        assert!(plan.take(&manual, vec![id("two")], |_| true).is_empty());
        plan.finish(&held, 6.0);
        plan.finish(&manual, 6.0);
        assert!(plan.next_automatic(&mut batch).is_none());
        let mut fresh = pass(&plan);
        assert!(plan.next_automatic(&mut fresh).is_some());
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
    fn a_delayed_boot_scan_cannot_refresh_an_expired_offer() {
        let mut plan = Plan::default();
        plan.replace(vec![(id("one"), 1)], 1.0);
        let stamp = plan.stamp();
        assert_eq!(
            plan.install_if_idle(&stamp, vec![(id("two"), 2)], TTL_MS + 2.0),
            None
        );
        assert_eq!(plan.expire(TTL_MS + 2.0), vec![1]);
        assert_eq!(
            plan.install_if_idle(&stamp, vec![(id("two"), 2)], TTL_MS + 3.0),
            None
        );
        assert_eq!(plan.rows(true).count(), 0);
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
