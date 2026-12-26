//! Own live session registration slots and their observable insertion order.
pub mod capacity;
pub mod effects;
mod listeners;
mod pane_adoption;
mod removal;
mod uploads;

pub use listeners::{ListenerSetup, SessionListeners};
pub use pane_adoption::{AdoptionEffect, PaneAdoption};
pub use removal::RemovalEffect;
pub use uploads::UploadRetirement;

use crate::{runtime_flights::RuntimeFlights, session_usage::SessionUsage};
use capacity::{OwnerCapacity, SessionCapacity};
use effects::{Driver, Turn};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    ops::Bound::{Excluded, Unbounded},
    rc::Rc,
    sync::Arc,
};

type Id = Vec<u16>;

#[derive(Default)]
pub struct LiveSessions {
    indices: HashMap<Id, Registered>,
    entries: BTreeMap<u32, Id>,
    sequence: u32,
    origin: Arc<()>,
    cleanup: RuntimeFlights<Cleanup>,
    vacancies: RuntimeFlights<VacancyPhase>,
    listeners: listeners::Registrations,
}

/// The original live counters stay with their slot across every effect.
/// Only the Office thread can observe or settle them.
pub type RegisteredUsage = Rc<RefCell<SessionUsage>>;

struct Registered {
    slot: u32,
    usage: RegisteredUsage,
    proof: Arc<()>,
}

/// Nonexclusive authority to complete effects for the captured registration.
pub struct SessionRegistration {
    id: Id,
    proof: Arc<()>,
}

struct Cleanup {
    killing: bool,
    phase: CleanupPhase,
    lifecycle: Option<removal::CleanupLifecycle>,
    removal: Option<removal::Removal>,
}

impl Cleanup {
    fn removal_admitted(&self) -> bool {
        self.lifecycle
            .as_ref()
            .is_none_or(removal::CleanupLifecycle::removal_admitted)
    }
}

#[derive(PartialEq)]
enum CleanupPhase {
    Pending,
    Published,
    Superseded,
}

/// Exclusive cleanup of one live registration, including a currently absent registration.
pub struct SessionCleanup {
    origin: Arc<()>,
    id: Id,
    generation: u32,
}

/// One restore may publish into the originally vacant slot and finish its effects.
pub struct SessionVacancy {
    origin: Arc<()>,
    id: Id,
    generation: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VacancyPhase {
    Pending,
    Published,
}

pub struct SessionCleanupPublication {
    pub removed_slot: Option<u32>,
}

impl LiveSessions {
    pub fn count(&self) -> usize {
        self.entries.len()
    }

    pub fn get(&self, id: &[u16]) -> Option<u32> {
        self.indices.get(id).map(|registration| registration.slot)
    }

    pub fn capture_registration(&self, id: Id) -> Option<SessionRegistration> {
        if self.cleanup_pending(&id) {
            return None;
        }
        let proof = Arc::clone(&self.indices.get(&id)?.proof);
        Some(SessionRegistration { id, proof })
    }

    pub fn registration_current(&self, registration: &SessionRegistration) -> bool {
        self.registered_id(registration).is_some()
    }

    /// Resolve the original session identity at the point of a native effect.
    pub fn registered_id<'a>(&self, registration: &'a SessionRegistration) -> Option<&'a [u16]> {
        self.indices
            .get(&registration.id)
            .filter(|row| Arc::ptr_eq(&row.proof, &registration.proof))
            .map(|_| registration.id.as_slice())
    }

    /// The console reports whether the new projection is a distinct Session object.
    pub fn register(&mut self, id: Id, replacing: bool, usage: RegisteredUsage) -> Option<u32> {
        if let Some(row) = self.indices.get_mut(&id) {
            let slot = row.slot;
            if replacing {
                row.usage = usage;
                row.proof = Arc::new(());
                self.revoke_vacancy(&id);
                self.supersede_cleanup(&id);
                self.listeners.revoke(&id);
            }
            return Some(slot);
        }
        let slot = self.sequence.checked_add(1)?;
        self.revoke_vacancy(&id);
        self.supersede_cleanup(&id);
        self.insert_slot(id, slot, usage);
        Some(slot)
    }

    fn insert_slot(&mut self, id: Id, slot: u32, usage: RegisteredUsage) {
        self.sequence = slot;
        self.indices.insert(
            id.clone(),
            Registered {
                slot,
                usage,
                proof: Arc::new(()),
            },
        );
        self.entries.insert(slot, id);
    }

    pub fn claim_vacancy(&mut self, id: Id) -> Option<SessionVacancy> {
        if self.get(&id).is_some() || self.cleanup_pending(&id) {
            return None;
        }
        let generation = self.vacancies.claim(id.clone(), VacancyPhase::Pending)?;
        Some(SessionVacancy {
            origin: Arc::clone(&self.origin),
            id,
            generation,
        })
    }

    pub fn vacancy_current(&self, vacancy: &SessionVacancy) -> bool {
        self.vacancy_is(vacancy, VacancyPhase::Pending)
    }

    /// True while the row published by this restore is still the original registration.
    pub fn vacancy_published(&self, vacancy: &SessionVacancy) -> bool {
        self.vacancy_is(vacancy, VacancyPhase::Published)
    }

    fn vacancy_is(&self, vacancy: &SessionVacancy, phase: VacancyPhase) -> bool {
        Arc::ptr_eq(&self.origin, &vacancy.origin)
            && self.vacancies.current(&vacancy.id) == Some(vacancy.generation)
            && self.vacancies.detail(&vacancy.id) == Some(&phase)
    }

    pub fn publish_vacancy(
        &mut self,
        vacancy: &SessionVacancy,
        usage: RegisteredUsage,
    ) -> Option<u32> {
        if !self.vacancy_current(vacancy) {
            return None;
        }
        let slot = self.sequence.checked_add(1)?;
        *self.vacancies.detail_mut(&vacancy.id)? = VacancyPhase::Published;
        self.insert_slot(vacancy.id.clone(), slot, usage);
        Some(slot)
    }

    /// New session publication checks capacity in the same operation as slot
    /// insertion. Adoption of a surviving session uses its ordinary vacancy.
    pub fn publish_new(
        &mut self,
        vacancy: &SessionVacancy,
        owner: Option<OwnerCapacity>,
        usage: RegisteredUsage,
    ) -> Result<Option<u32>, SessionCapacity> {
        if !self.vacancy_current(vacancy) {
            return Ok(None);
        }
        let total = u32::try_from(self.count()).unwrap_or(u32::MAX);
        let capacity = SessionCapacity::evaluate(total, owner);
        if capacity.full() {
            return Err(capacity);
        }
        Ok(self.publish_vacancy(vacancy, usage))
    }

    pub fn release_vacancy(&mut self, vacancy: &SessionVacancy) -> bool {
        Arc::ptr_eq(&self.origin, &vacancy.origin)
            && self.vacancies.release(&vacancy.id, vacancy.generation)
    }

    fn revoke_vacancy(&mut self, id: &[u16]) {
        if let Some(generation) = self.vacancies.current(id) {
            self.vacancies.release(id, generation);
        }
    }

    pub fn remove(&mut self, id: &[u16]) -> Option<u32> {
        let slot = self.remove_slot(id)?;
        self.supersede_cleanup(id);
        Some(slot)
    }

    fn remove_slot(&mut self, id: &[u16]) -> Option<u32> {
        let slot = self.indices.remove(id)?.slot;
        self.entries.remove(&slot);
        self.revoke_vacancy(id);
        self.listeners.revoke(id);
        Some(slot)
    }

    /// Reserve or join listener setup for the current session registration.
    pub fn begin_listener_setup(&mut self, id: Id) -> Option<ListenerSetup> {
        let may_start = self.indices.contains_key(&id) && !self.cleanup_pending(&id);
        self.listeners.begin(id, may_start)
    }

    pub fn authorize_listener_install(&mut self, claim: &SessionListeners) -> bool {
        !self.cleanup_pending(claim.session_id()) && self.listeners.authorize_install(claim)
    }

    pub fn finish_listener_setup(&mut self, claim: &SessionListeners, installed: bool) {
        self.listeners.finish(claim, installed);
    }

    pub fn listener_setup_open(&self) -> bool {
        self.listeners.is_open()
    }

    pub fn stop_listener_setup(&mut self) {
        self.listeners.stop_setup();
    }

    pub fn release_listeners(&mut self, listeners: &SessionListeners) -> bool {
        self.listeners.release(listeners)
    }

    pub fn cleanup_pending(&self, id: &[u16]) -> bool {
        self.cleanup.current(id).is_some()
    }

    pub fn protects_saved_record(&self, id: &[u16]) -> bool {
        self.indices.contains_key(id)
            || self.cleanup_pending(id)
            || self.vacancies.current(id).is_some()
    }

    pub fn cleanup_killing(&self, id: &[u16]) -> bool {
        self.cleanup
            .detail(id)
            .is_some_and(|claim| claim.killing && claim.phase != CleanupPhase::Superseded)
    }

    pub fn claim_cleanup(&mut self, id: Id, killing: bool) -> Option<SessionCleanup> {
        let generation = self.cleanup.claim(
            id.clone(),
            Cleanup {
                killing,
                phase: CleanupPhase::Pending,
                lifecycle: None,
                removal: None,
            },
        )?;
        if let Some(row) = self.indices.get_mut(&id) {
            row.proof = Arc::new(());
        }
        self.revoke_vacancy(&id);
        Some(SessionCleanup {
            origin: Arc::clone(&self.origin),
            id,
            generation,
        })
    }

    /// Admit a user-selected deletion only against the original live registration.
    pub fn claim_registered_cleanup(
        &mut self,
        registration: &SessionRegistration,
        killing: bool,
    ) -> Option<SessionCleanup> {
        let id = self.registered_id(registration)?.to_vec();
        self.claim_cleanup(id, killing)
    }

    pub fn cleanup_current(&self, claim: &SessionCleanup) -> bool {
        self.cleanup_phase(claim)
            .is_some_and(|phase| *phase != CleanupPhase::Superseded)
    }

    pub fn cleanup_published(&self, claim: &SessionCleanup) -> bool {
        self.cleanup_phase(claim) == Some(&CleanupPhase::Published)
    }

    pub fn reserve_cleanup_lifecycle(
        &mut self,
        claim: &SessionCleanup,
    ) -> Option<Driver<RemovalEffect>> {
        if self.cleanup_phase(claim)? != &CleanupPhase::Pending {
            return None;
        }
        let cleanup = self.cleanup.detail_mut(&claim.id)?;
        if cleanup.lifecycle.is_some() || cleanup.removal.is_some() {
            return None;
        }
        cleanup
            .lifecycle
            .insert(removal::CleanupLifecycle::new(cleanup.killing))
            .reserve_driver()
    }

    pub fn authorize_cleanup_turn(
        &mut self,
        claim: &SessionCleanup,
        turn: &Turn<RemovalEffect>,
    ) -> bool {
        let Some(published) = self.cleanup_publication(claim) else {
            return false;
        };
        self.cleanup
            .detail_mut(&claim.id)
            .and_then(|cleanup| cleanup.lifecycle.as_mut())
            .is_some_and(|lifecycle| lifecycle.authorize(turn, published))
    }

    /// Prepare the effects while the original live registration and layout are visible.
    pub fn begin_removal(
        &mut self,
        claim: &SessionCleanup,
        guarded: bool,
        pinned: bool,
    ) -> Option<bool> {
        if self.cleanup_phase(claim)? != &CleanupPhase::Pending {
            return None;
        }
        let live = self.get(&claim.id).is_some();
        let cleanup = self.cleanup.detail_mut(&claim.id)?;
        if !cleanup.removal_admitted() || cleanup.removal.is_some() || (guarded && !live) {
            return None;
        }
        cleanup.removal = Some(removal::Removal::new(live, cleanup.killing, guarded));
        Some(live && cleanup.killing && !pinned)
    }

    pub fn reserve_removal_driver(
        &mut self,
        claim: &SessionCleanup,
    ) -> Option<Driver<RemovalEffect>> {
        if self.cleanup_phase(claim)? != &CleanupPhase::Pending {
            return None;
        }
        self.cleanup
            .detail_mut(&claim.id)?
            .removal
            .as_mut()?
            .reserve_driver()
    }

    /// Roll back only the original live registration and its selected snapshot.
    pub fn reserve_partial_cleanup_driver(
        &mut self,
        claim: &SessionCleanup,
        saved: bool,
    ) -> Option<Driver<RemovalEffect>> {
        if self.cleanup_phase(claim)? != &CleanupPhase::Pending || self.get(&claim.id).is_none() {
            return None;
        }
        let cleanup = self.cleanup.detail_mut(&claim.id)?;
        if !cleanup.killing || cleanup.lifecycle.is_some() || cleanup.removal.is_some() {
            return None;
        }
        cleanup
            .removal
            .insert(removal::Removal::partial(saved))
            .reserve_driver()
    }

    pub fn authorize_removal_turn(
        &mut self,
        claim: &SessionCleanup,
        turn: &Turn<RemovalEffect>,
    ) -> bool {
        let Some(published) = self.cleanup_publication(claim) else {
            return false;
        };
        self.cleanup
            .detail_mut(&claim.id)
            .and_then(|cleanup| cleanup.removal.as_mut())
            .is_some_and(|removal| removal.authorize(turn, published))
    }

    fn cleanup_publication(&self, claim: &SessionCleanup) -> Option<bool> {
        match self.cleanup_phase(claim)? {
            CleanupPhase::Pending => Some(false),
            CleanupPhase::Published => Some(true),
            CleanupPhase::Superseded => None,
        }
    }

    fn allows_cleanup_publication(
        &self,
        claim: &SessionCleanup,
        publication: RemovalEffect,
    ) -> bool {
        self.cleanup_phase(claim) == Some(&CleanupPhase::Pending)
            && self.cleanup.detail(&claim.id).is_some_and(|cleanup| {
                cleanup.removal_admitted()
                    && cleanup
                        .removal
                        .as_ref()
                        .map_or(publication == RemovalEffect::RemoveSlot, |removal| {
                            removal.allows_publication(publication)
                        })
            })
    }

    /// Remove the original slot exactly once. The claim still guards publication
    /// of its layout and notification until the caller releases it.
    pub fn publish_cleanup(&mut self, claim: &SessionCleanup) -> Option<SessionCleanupPublication> {
        if !self.allows_cleanup_publication(claim, RemovalEffect::RemoveSlot) {
            return None;
        }
        self.remove_claimed_slot(claim)
    }

    fn remove_claimed_slot(&mut self, claim: &SessionCleanup) -> Option<SessionCleanupPublication> {
        self.cleanup.detail_mut(&claim.id)?.phase = CleanupPhase::Published;
        Some(SessionCleanupPublication {
            removed_slot: self.remove_slot(&claim.id),
        })
    }

    /// Visit only current registrations in their observable order. A slot
    /// already being settled is left for that write or the next sample.
    pub fn visit_usage(&self, mut visit: impl FnMut(&[u16], &mut SessionUsage)) {
        for id in self.entries.values() {
            if let Ok(mut usage) = self.indices[id].usage.try_borrow_mut() {
                visit(id, &mut usage);
            }
        }
    }

    /// Update the original saved row in the same synchronous transition as its
    /// live registration. A failed write leaves the live slot available.
    pub fn publish_saved_cleanup<T, E>(
        &mut self,
        claim: &SessionCleanup,
        write: impl FnOnce(&[u16], &mut SessionUsage) -> Result<T, E>,
    ) -> Result<Option<(SessionCleanupPublication, T)>, E> {
        self.publish_saved(claim, RemovalEffect::Retire, write)
    }

    /// Rollback may save the current row without retiring its lifetime usage.
    pub fn publish_cleanup_snapshot<T, E>(
        &mut self,
        claim: &SessionCleanup,
        write: impl FnOnce(&[u16]) -> Result<T, E>,
    ) -> Result<Option<(SessionCleanupPublication, T)>, E> {
        self.publish_saved(claim, RemovalEffect::SaveSnapshot, |id, _| write(id))
    }

    fn publish_saved<T, E>(
        &mut self,
        claim: &SessionCleanup,
        publication: RemovalEffect,
        write: impl FnOnce(&[u16], &mut SessionUsage) -> Result<T, E>,
    ) -> Result<Option<(SessionCleanupPublication, T)>, E> {
        if !self.allows_cleanup_publication(claim, publication) || !self.cleanup_killing(&claim.id)
        {
            return Ok(None);
        }
        let Some(mut usage) = self
            .indices
            .get(&claim.id)
            .and_then(|row| row.usage.try_borrow_mut().ok())
        else {
            return Ok(None);
        };
        let saved = write(&claim.id, &mut usage)?;
        drop(usage);
        Ok(self
            .remove_claimed_slot(claim)
            .map(|publication| (publication, saved)))
    }

    pub fn release_cleanup(&mut self, claim: &SessionCleanup) -> bool {
        Arc::ptr_eq(&self.origin, &claim.origin)
            && self.cleanup.release(&claim.id, claim.generation)
    }

    pub fn clear_cleanups(&mut self) {
        self.cleanup.clear();
    }

    fn cleanup_phase(&self, claim: &SessionCleanup) -> Option<&CleanupPhase> {
        if !Arc::ptr_eq(&self.origin, &claim.origin)
            || self.cleanup.current(&claim.id) != Some(claim.generation)
        {
            return None;
        }
        self.cleanup.detail(&claim.id).map(|entry| &entry.phase)
    }

    fn supersede_cleanup(&mut self, id: &[u16]) {
        if let Some(claim) = self.cleanup.detail_mut(id) {
            claim.phase = CleanupPhase::Superseded;
        }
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
        self.listeners.clear();
        self.indices.clear();
        self.entries.clear();
        self.clear_cleanups();
        self.vacancies.clear();
    }
}

#[cfg(test)]
mod tests;
