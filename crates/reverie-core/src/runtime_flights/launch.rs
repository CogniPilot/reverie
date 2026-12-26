//! Exclusive employee and conversation claims for session creation.
pub mod effects;

use crate::live_sessions::effects::Sequence;
use effects::LaunchEffect;
use std::{collections::HashMap, sync::Arc};

const PREPARATION_MS: f64 = 120_000.0;

#[derive(Clone, Eq, Hash, PartialEq)]
enum Key {
    Employee(Vec<u16>),
    Thread(Vec<u16>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    EmployeeBusy,
    ThreadBusy,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retention {
    Held,
    OwnershipLost,
    NotApplicable,
}

pub struct Holder {
    pub session: Vec<u16>,
    pub thread: Option<Vec<u16>>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum HolderDecision {
    Ready,
    Stop(usize),
    Blocked { index: usize, owner_only: bool },
    Changed,
}

#[derive(Clone, Copy)]
enum Phase {
    Preparing(f64),
    Stopping,
    Stopped,
    Dispatching,
    Unconfirmed,
}

impl Phase {
    fn blocks(self, now: f64) -> bool {
        !matches!(self, Self::Preparing(deadline) if now >= deadline)
    }

    fn can_dispatch(self, now: f64) -> bool {
        matches!(self, Self::Stopped) || matches!(self, Self::Preparing(deadline) if now < deadline)
    }
}

struct Flight {
    keys: [Option<Key>; 2],
    phase: Phase,
    effects: Option<Sequence<LaunchEffect>>,
}

pub struct LaunchClaim {
    owner: Arc<()>,
    generation: u32,
}

#[derive(Default)]
pub struct LaunchFlights {
    owner: Arc<()>,
    sequence: u32,
    keys: HashMap<Key, u32>,
    flights: HashMap<u32, Flight>,
}

impl LaunchFlights {
    /// Check every key before taking any of them. Only preparation can expire.
    pub fn claim(
        &mut self,
        employee: Option<Vec<u16>>,
        thread: Option<Vec<u16>>,
        now: f64,
    ) -> Result<LaunchClaim, Refusal> {
        let deadline = now + PREPARATION_MS;
        if !deadline.is_finite() {
            return Err(Refusal::Unavailable);
        }
        let keys = [
            employee.filter(|id| !id.is_empty()).map(Key::Employee),
            thread.filter(|id| !id.is_empty()).map(Key::Thread),
        ];
        for key in keys.iter().flatten() {
            if self
                .by_key(key)
                .is_some_and(|flight| flight.phase.blocks(now))
            {
                return Err(match key {
                    Key::Employee(_) => Refusal::EmployeeBusy,
                    Key::Thread(_) => Refusal::ThreadBusy,
                });
            }
        }
        let generation = self.sequence.checked_add(1).ok_or(Refusal::Unavailable)?;
        self.sequence = generation;
        for key in keys.iter().flatten() {
            if let Some(expired) = self.keys.get(key).copied() {
                self.remove(expired);
            }
        }
        for key in keys.iter().flatten() {
            self.keys.insert(key.clone(), generation);
        }
        self.flights.insert(
            generation,
            Flight {
                keys,
                phase: Phase::Preparing(deadline),
                effects: None,
            },
        );
        Ok(LaunchClaim {
            owner: Arc::clone(&self.owner),
            generation,
        })
    }

    pub fn current(&self, claim: &LaunchClaim, now: f64) -> bool {
        self.current_flight(claim, now).is_some()
    }

    pub fn plan_holder(
        &self,
        claim: &LaunchClaim,
        holders: &[Holder],
        replaces: Option<&[u16]>,
        agent_caller: bool,
        now: f64,
    ) -> HolderDecision {
        let Some(flight) = self.current_flight(claim, now) else {
            return HolderDecision::Changed;
        };
        let Some(Key::Thread(thread)) = &flight.keys[1] else {
            return HolderDecision::Ready;
        };
        let mut blocked = holders.iter().enumerate().filter(|(_, holder)| {
            holder.thread.as_ref() == Some(thread) || replaces == Some(holder.session.as_slice())
        });
        let Some((index, first)) = blocked.next() else {
            return HolderDecision::Ready;
        };
        let only_original = replaces == Some(first.session.as_slice())
            && blocked.all(|(_, row)| replaces == Some(row.session.as_slice()));
        if only_original
            && !agent_caller
            && flight.effects.is_none()
            && matches!(flight.phase, Phase::Preparing(_))
        {
            return HolderDecision::Stop(index);
        }
        HolderDecision::Blocked {
            index,
            owner_only: only_original && agent_caller,
        }
    }

    pub fn begin_stop(&mut self, claim: &LaunchClaim, now: f64) -> bool {
        let Some(flight) = self.owned_mut(claim) else {
            return false;
        };
        if flight.effects.is_some()
            || !matches!(flight.phase, Phase::Preparing(deadline) if now < deadline)
        {
            return false;
        }
        flight.phase = Phase::Stopping;
        true
    }

    pub fn finish_stop(&mut self, claim: &LaunchClaim) -> bool {
        let Some(flight) = self.owned_mut(claim) else {
            return false;
        };
        if !matches!(flight.phase, Phase::Stopping) {
            return false;
        }
        flight.phase = Phase::Stopped;
        true
    }

    pub fn release(&mut self, claim: &LaunchClaim) -> bool {
        let Some(flight) = self.owned_mut(claim) else {
            return false;
        };
        if matches!(flight.phase, Phase::Stopping | Phase::Unconfirmed) {
            return false;
        }
        self.remove(claim.generation);
        true
    }

    pub fn retain_unconfirmed(&mut self, claim: &LaunchClaim) -> Retention {
        let Some(flight) = self.owned_mut(claim) else {
            return Retention::OwnershipLost;
        };
        if flight.keys.iter().all(Option::is_none) {
            self.remove(claim.generation);
            return Retention::NotApplicable;
        }
        flight.phase = Phase::Unconfirmed;
        Retention::Held
    }

    fn by_key(&self, key: &Key) -> Option<&Flight> {
        self.flights.get(self.keys.get(key)?)
    }

    fn current_flight(&self, claim: &LaunchClaim, now: f64) -> Option<&Flight> {
        if !Arc::ptr_eq(&self.owner, &claim.owner) {
            return None;
        }
        self.flights.get(&claim.generation).filter(|flight| {
            !matches!(flight.phase, Phase::Unconfirmed) && flight.phase.blocks(now)
        })
    }

    fn owned_mut(&mut self, claim: &LaunchClaim) -> Option<&mut Flight> {
        if !Arc::ptr_eq(&self.owner, &claim.owner) {
            return None;
        }
        self.flights.get_mut(&claim.generation)
    }

    fn remove(&mut self, generation: u32) {
        if let Some(flight) = self.flights.remove(&generation) {
            for key in flight.keys.iter().flatten() {
                self.keys.remove(key);
            }
        }
    }
}

#[cfg(test)]
mod tests;
