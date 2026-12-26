//! Revocable listener authority for exact session registrations.
use super::Id;
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub struct SessionListeners {
    id: Id,
    active: Arc<AtomicBool>,
}

impl SessionListeners {
    /// Check the retained registration without allocating a session key for each event.
    pub fn current(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub(super) fn session_id(&self) -> &[u16] {
        &self.id
    }
}

pub enum ListenerSetup {
    Start { id: u32, claim: SessionListeners },
    Join(u32),
}

#[derive(PartialEq, Eq)]
enum Phase {
    ReadingSettings,
    Installing,
    Attached,
}

struct Registration {
    setup: u32,
    phase: Phase,
    active: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct Registrations {
    entries: HashMap<Id, Registration>,
    sequence: u32,
    closed: bool,
}

impl Registrations {
    pub(super) fn is_open(&self) -> bool {
        !self.closed
    }

    pub(super) fn begin(&mut self, id: Id, may_start: bool) -> Option<ListenerSetup> {
        if self.closed {
            return None;
        }
        match self.entries.entry(id.clone()) {
            Entry::Occupied(entry) => {
                let registration = entry.get();
                (registration.phase != Phase::Attached)
                    .then_some(ListenerSetup::Join(registration.setup))
            }
            Entry::Vacant(entry) if may_start => {
                self.sequence = self.sequence.checked_add(1)?;
                let active = Arc::new(AtomicBool::new(true));
                entry.insert(Registration {
                    setup: self.sequence,
                    phase: Phase::ReadingSettings,
                    active: Arc::clone(&active),
                });
                Some(ListenerSetup::Start {
                    id: self.sequence,
                    claim: SessionListeners { id, active },
                })
            }
            Entry::Vacant(_) => None,
        }
    }

    pub(super) fn authorize_install(&mut self, claim: &SessionListeners) -> bool {
        let Some(registration) = self.registration_mut(claim) else {
            return false;
        };
        if registration.phase != Phase::ReadingSettings {
            return false;
        }
        registration.phase = Phase::Installing;
        true
    }

    pub(super) fn finish(&mut self, claim: &SessionListeners, installed: bool) {
        let Some(registration) = self.registration_mut(claim) else {
            return;
        };
        if installed && registration.phase == Phase::Installing {
            registration.phase = Phase::Attached;
        } else if registration.phase != Phase::Attached {
            self.revoke(&claim.id);
        }
    }

    fn registration_mut(&mut self, claim: &SessionListeners) -> Option<&mut Registration> {
        self.entries
            .get_mut(&claim.id)
            .filter(|entry| Arc::ptr_eq(&entry.active, &claim.active))
    }

    pub(super) fn stop_setup(&mut self) {
        self.closed = true;
        self.entries.retain(|_, registration| {
            if registration.phase == Phase::Attached {
                return true;
            }
            registration.active.store(false, Ordering::Release);
            false
        });
    }

    pub(super) fn release(&mut self, claim: &SessionListeners) -> bool {
        if self.registration_mut(claim).is_none() {
            return false;
        }
        self.revoke(&claim.id);
        true
    }

    pub(super) fn revoke(&mut self, id: &[u16]) {
        if let Some(registration) = self.entries.remove(id) {
            registration.active.store(false, Ordering::Release);
        }
    }

    pub(super) fn clear(&mut self) {
        for (_, registration) in self.entries.drain() {
            registration.active.store(false, Ordering::Release);
        }
    }
}

impl Drop for Registrations {
    fn drop(&mut self) {
        self.clear();
    }
}
