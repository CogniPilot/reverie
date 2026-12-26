//! Process-local registrations for terminals observed by the Office.
use indexmap::IndexMap;
use std::{
    collections::{HashMap, hash_map},
    sync::Arc,
};

struct Entry<T> {
    generation: Arc<()>,
    row: T,
}

/// A selection of one registration and its observed pane. A textual session
/// ID or persisted observation cannot reconstruct this selection.
#[derive(Clone)]
pub struct MuxRegistration {
    id: Vec<u16>,
    generation: Arc<()>,
    pane: MuxPaneObservation,
}

impl PartialEq for MuxRegistration {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && Arc::ptr_eq(&self.generation, &other.generation)
            && self.pane == other.pane
    }
}

/// The original caller of a create or respawn operation owns this claim until release.
pub struct PaneMutation {
    id: Vec<u16>,
    generation: Arc<()>,
}

struct ActiveMutation {
    generation: Arc<()>,
    phase: MutationPhase,
}

#[derive(PartialEq)]
enum MutationPhase {
    Reserved,
    Published,
    Revoked,
}

impl ActiveMutation {
    fn matches(&self, permit: &PaneMutation) -> bool {
        Arc::ptr_eq(&self.generation, &permit.generation)
    }

    fn publish(&mut self, permit: &PaneMutation) -> bool {
        if self.phase != MutationPhase::Reserved || !self.matches(permit) {
            return false;
        }
        self.phase = MutationPhase::Published;
        true
    }
}

/// Preserve the transport's original names and numeric observations exactly.
/// Reading this metadata alone conveys no authority over a process.
#[derive(Clone, PartialEq)]
pub struct MuxPaneObservation {
    pub name: Option<Vec<u16>>,
    pub pid: Option<f64>,
}

pub struct MuxRegistry<T> {
    entries: IndexMap<Vec<u16>, Entry<T>>,
    mutations: HashMap<Vec<u16>, ActiveMutation>,
}

impl<T> Default for MuxRegistry<T> {
    fn default() -> Self {
        Self {
            entries: IndexMap::new(),
            mutations: HashMap::new(),
        }
    }
}

impl<T> MuxRegistry<T> {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: &[u16]) -> Option<&T> {
        self.entries.get(id).map(|entry| &entry.row)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&[u16], &T)> {
        self.entries
            .iter()
            .map(|(id, entry)| (id.as_slice(), &entry.row))
    }

    pub fn into_rows(self) -> impl Iterator<Item = T> {
        self.entries.into_values().map(|entry| entry.row)
    }

    pub fn insert(&mut self, id: Vec<u16>, row: T) -> Option<T> {
        self.invalidate_mutation(&id);
        self.insert_row(id, row)
    }

    fn insert_row(&mut self, id: Vec<u16>, row: T) -> Option<T> {
        self.entries
            .insert(
                id,
                Entry {
                    row,
                    generation: Arc::default(),
                },
            )
            .map(|entry| entry.row)
    }

    pub fn remove(&mut self, id: &[u16]) -> Option<T> {
        let entry = self.entries.shift_remove(id)?;
        self.invalidate_mutation(id);
        Some(entry.row)
    }

    pub fn begin_mutation(&mut self, id: Vec<u16>) -> Option<PaneMutation> {
        let hash_map::Entry::Vacant(entry) = self.mutations.entry(id.clone()) else {
            return None;
        };
        let generation = Arc::default();
        entry.insert(ActiveMutation {
            generation: Arc::clone(&generation),
            phase: MutationPhase::Reserved,
        });
        Some(PaneMutation { id, generation })
    }

    pub fn has_mutations(&self) -> bool {
        !self.mutations.is_empty()
    }

    pub fn mutating(&self, id: &[u16]) -> bool {
        self.mutations.contains_key(id)
    }

    pub fn owns_mutation(&self, permit: &PaneMutation) -> bool {
        self.match_mutation(permit)
            .is_some_and(|entry| entry.phase != MutationPhase::Revoked)
    }

    pub fn publish_created(&mut self, permit: &PaneMutation, row: T) -> Result<Option<T>, T> {
        if !self
            .mutations
            .get_mut(&permit.id)
            .is_some_and(|entry| entry.publish(permit))
        {
            return Err(row);
        }
        Ok(self.insert_row(permit.id.clone(), row))
    }

    pub fn publish_respawned(&mut self, permit: &PaneMutation) -> bool {
        let Some(row) = self.entries.get_mut(&permit.id) else {
            return false;
        };
        if !self
            .mutations
            .get_mut(&permit.id)
            .is_some_and(|entry| entry.publish(permit))
        {
            return false;
        }
        row.generation = Arc::default();
        true
    }

    pub fn release_mutation(&mut self, permit: &PaneMutation) {
        if self.match_mutation(permit).is_some() {
            self.mutations.remove(&permit.id);
        }
    }

    pub fn observe(&self, id: &[u16], pane: MuxPaneObservation) -> Option<MuxRegistration> {
        let entry = self.entries.get(id)?;
        Some(MuxRegistration {
            id: id.to_vec(),
            generation: Arc::clone(&entry.generation),
            pane,
        })
    }

    pub fn current(
        &self,
        registration: &MuxRegistration,
        name: Option<&[u16]>,
        pid: Option<f64>,
    ) -> bool {
        registration.pane.name.as_deref() == name
            && registration.pane.pid == pid
            && self
                .entries
                .get(&registration.id)
                .is_some_and(|entry| Arc::ptr_eq(&entry.generation, &registration.generation))
    }

    fn invalidate_mutation(&mut self, id: &[u16]) {
        if let Some(entry) = self.mutations.get_mut(id) {
            entry.phase = MutationPhase::Revoked;
        }
    }

    fn match_mutation(&self, permit: &PaneMutation) -> Option<&ActiveMutation> {
        self.mutations
            .get(&permit.id)
            .filter(|entry| entry.matches(permit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(pid: f64) -> MuxPaneObservation {
        MuxPaneObservation {
            name: Some(vec![1]),
            pid: Some(pid),
        }
    }

    #[test]
    fn returning_original_row_does_not_revive_prior_selection() {
        let mut registry = MuxRegistry::default();
        registry.insert(vec![1], "original");
        let original = registry.observe(&[1], pane(42.0)).unwrap();
        assert!(registry.current(&original, Some(&[1]), Some(42.0)));
        assert!(!registry.current(&original, Some(&[1]), Some(43.0)));
        registry.insert(vec![1], "replacement");
        registry.insert(vec![1], "original");
        assert!(!registry.current(&original, Some(&[1]), Some(42.0)));
        let latest = registry.observe(&[1], pane(42.0)).unwrap();
        assert!(registry.current(&latest, Some(&[1]), Some(42.0)));

        let mut other_registry = MuxRegistry::default();
        other_registry.insert(vec![1], "original");
        assert!(!other_registry.current(&latest, Some(&[1]), Some(42.0)));
    }

    #[test]
    fn competing_membership_writes_do_not_revive_an_absent_pane_claim() {
        let mut registry = MuxRegistry::default();
        let claim = registry.begin_mutation(vec![1]).unwrap();
        assert!(registry.begin_mutation(vec![1]).is_none());
        registry.insert(vec![2], "other pane");
        assert!(registry.owns_mutation(&claim));
        registry.insert(vec![1], "unexpected");
        registry.remove(&[1]);
        assert!(!registry.owns_mutation(&claim));
        assert_eq!(registry.publish_created(&claim, "stale"), Err("stale"));
        registry.release_mutation(&claim);
        let next = registry.begin_mutation(vec![1]).unwrap();
        registry.release_mutation(&claim);
        assert_eq!(registry.publish_created(&next, "registered"), Ok(None));
        assert_eq!(registry.publish_created(&next, "again"), Err("again"));
        assert!(registry.owns_mutation(&next));
        assert_eq!(registry.get(&[1]), Some(&"registered"));
    }

    #[test]
    fn respawn_revokes_existing_observations_without_replacing_the_projection() {
        let mut registry = MuxRegistry::default();
        registry.insert(vec![1], "same projection");
        let original = registry.observe(&[1], pane(42.0)).unwrap();
        let respawn = registry.begin_mutation(vec![1]).unwrap();
        assert!(registry.publish_respawned(&respawn));
        assert!(!registry.publish_respawned(&respawn));
        assert!(!registry.current(&original, Some(&[1]), Some(42.0)));
        assert_eq!(registry.get(&[1]), Some(&"same projection"));
    }
}
