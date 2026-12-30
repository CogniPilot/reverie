//! Work admission and exclusive claims for in-process session runtime operations.
use std::collections::HashMap;

pub mod attached_start;
pub mod change;
pub mod creation;
pub mod employee;
pub mod launch;
pub mod owner_restart;
pub mod selection;

pub struct RestartEvidence {
    pub busy: bool,
    pub working: bool,
    pub running_tasks: bool,
    pub open_dialog: bool,
    pub last_submit_at: f64,
    pub last_activity_at: f64,
}

pub struct RestartEligibility {
    pub blocked: bool,
    pub recoverable: bool,
}

impl RestartEvidence {
    pub fn eligibility(&self, now: f64) -> RestartEligibility {
        let recent = |stamp, window| is_recent(stamp, now, window);
        let recent_work = recent(self.last_submit_at, 30_000.0)
            || ((self.busy || self.working) && recent(self.last_activity_at, 30_000.0));
        RestartEligibility {
            blocked: self.running_tasks || self.working || recent_work || self.open_dialog,
            recoverable: self.busy
                && !self.running_tasks
                && !self.open_dialog
                && !recent(self.last_submit_at, 120_000.0),
        }
    }
}

fn is_recent(stamp: f64, now: f64, window: f64) -> bool {
    !stamp.is_finite() || (stamp > 0.0 && now - stamp < window)
}

/// Each claim survives until the operation that acquired it releases it.
pub struct RuntimeFlights<T = ()> {
    occupied: HashMap<Vec<u16>, (u32, T)>,
    sequence: u32,
}

impl<T> Default for RuntimeFlights<T> {
    fn default() -> Self {
        Self {
            occupied: HashMap::new(),
            sequence: 0,
        }
    }
}

impl<T> RuntimeFlights<T> {
    pub fn current(&self, id: &[u16]) -> Option<u32> {
        self.occupied.get(id).map(|(generation, _)| *generation)
    }

    pub fn detail(&self, id: &[u16]) -> Option<&T> {
        self.occupied.get(id).map(|(_, detail)| detail)
    }

    pub(crate) fn detail_mut(&mut self, id: &[u16]) -> Option<&mut T> {
        self.occupied.get_mut(id).map(|(_, detail)| detail)
    }

    pub fn claim(&mut self, id: Vec<u16>, detail: T) -> Option<u32> {
        let std::collections::hash_map::Entry::Vacant(entry) = self.occupied.entry(id) else {
            return None;
        };
        self.sequence = self.sequence.checked_add(1)?;
        entry.insert((self.sequence, detail));
        Some(self.sequence)
    }

    pub fn release(&mut self, id: &[u16], generation: u32) -> bool {
        if self.current(id) != Some(generation) {
            return false;
        }
        self.occupied.remove(id);
        true
    }

    pub fn clear(&mut self) {
        self.occupied.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_operation_cannot_release_a_replacement() {
        let id: Vec<_> = "saved session".encode_utf16().collect();
        let mut runtime = RuntimeFlights::default();
        let first = runtime.claim(id.clone(), true).unwrap();
        assert!(runtime.claim(id.clone(), false).is_none());
        assert_eq!(runtime.detail(&id), Some(&true));
        assert!(runtime.release(&id, first));
        let second = runtime.claim(id.clone(), false).unwrap();
        assert!(!runtime.release(&id, first));
        assert_eq!(runtime.current(&id), Some(second));
        assert_eq!(runtime.detail(&id), Some(&false));
    }
}
