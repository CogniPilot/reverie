//! Admission, retry pacing and rotation for disposable worker viewer repairs.

use crate::runtime_flights::RuntimeFlights;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

const BACKOFF_MS: [f64; 5] = [2_000., 5_000., 15_000., 30_000., 60_000.];
const MAX_ATTEMPTS: u32 = 1_000;
const MAX_OUTCOMES: usize = 200;

#[derive(Default)]
pub struct ViewerRepairs {
    identity: Arc<()>,
    flights: RuntimeFlights,
    retries: HashMap<Vec<u16>, Retry>,
    outcomes: VecDeque<Outcome>,
    last_automatic: Option<Vec<u16>>,
    sweep: Option<Sweep>,
}

struct Retry {
    binding: Vec<u16>,
    count: u32,
    next: f64,
}

struct Outcome {
    employee: Vec<u16>,
    binding: Vec<u16>,
    reason: String,
}

struct Sweep {
    identity: Arc<()>,
    admitted: bool,
}

/// This claim reserves a scheduler slot. The application must authorize the repair itself.
pub struct ViewerRepair {
    owner: Arc<()>,
    employee: Vec<u16>,
    binding: Vec<u16>,
    generation: u32,
}

pub enum Refusal {
    Busy,
    Unavailable,
}

pub struct ViewerRepairSweep {
    identity: Arc<()>,
    indices: Vec<usize>,
}

impl ViewerRepairSweep {
    pub fn indices(&self) -> &[usize] {
        &self.indices
    }
}

pub struct ViewerRepairStatus<'a> {
    pub connecting: bool,
    pub attempts: u32,
    pub retry_after_ms: f64,
    pub last_reason: Option<&'a str>,
}

impl ViewerRepairs {
    pub fn begin(
        &mut self,
        employee: Vec<u16>,
        binding: Vec<u16>,
        automatic: bool,
        now: f64,
    ) -> Result<ViewerRepair, Refusal> {
        if self.flights.current(&employee).is_some() {
            return Err(Refusal::Busy);
        }
        let previous = self.retry(&employee, &binding);
        let sweep_used = self.sweep.as_ref().is_some_and(|sweep| sweep.admitted);
        if !now.is_finite()
            || (automatic && (sweep_used || previous.is_some_and(|retry| now < retry.next)))
        {
            return Err(Refusal::Unavailable);
        }
        let count = previous.map_or(0, |retry| retry.count);
        let generation = self
            .flights
            .claim(employee.clone(), ())
            .ok_or(Refusal::Unavailable)?;
        let delay = BACKOFF_MS[(count as usize).min(BACKOFF_MS.len() - 1)];
        self.retries.insert(
            employee.clone(),
            Retry {
                binding: binding.clone(),
                count: (count + 1).min(MAX_ATTEMPTS),
                next: now + delay,
            },
        );
        if automatic {
            self.last_automatic = Some(employee.clone());
            if let Some(sweep) = &mut self.sweep {
                sweep.admitted = true;
            }
        }
        Ok(ViewerRepair {
            owner: Arc::clone(&self.identity),
            employee,
            binding,
            generation,
        })
    }

    fn retry(&self, employee: &[u16], binding: &[u16]) -> Option<&Retry> {
        self.retries
            .get(employee)
            .filter(|retry| retry.binding == binding)
    }

    pub fn status(&self, employee: &[u16], binding: &[u16], now: f64) -> ViewerRepairStatus<'_> {
        let retry = self.retry(employee, binding);
        ViewerRepairStatus {
            connecting: self.flights.current(employee).is_some(),
            attempts: retry.map_or(0, |row| row.count),
            retry_after_ms: retry.map_or(0., |row| (row.next - now).ceil().max(0.)),
            last_reason: self
                .outcomes
                .iter()
                .find(|row| row.employee == employee && row.binding == binding)
                .map(|row| row.reason.as_str()),
        }
    }

    fn owns(&self, claim: &ViewerRepair) -> bool {
        Arc::ptr_eq(&self.identity, &claim.owner)
            && self.flights.current(&claim.employee) == Some(claim.generation)
    }

    pub fn record(&mut self, claim: &ViewerRepair, reason: String, reset_retry: bool) -> bool {
        if !self.owns(claim) {
            return false;
        }
        if reset_retry {
            self.clear_retry(&claim.employee);
        }
        if let Some(row) = self
            .outcomes
            .iter_mut()
            .find(|row| row.employee == claim.employee)
        {
            row.binding.clone_from(&claim.binding);
            row.reason = reason;
        } else {
            if self.outcomes.len() == MAX_OUTCOMES {
                self.outcomes.pop_front();
            }
            self.outcomes.push_back(Outcome {
                employee: claim.employee.clone(),
                binding: claim.binding.clone(),
                reason,
            });
        }
        true
    }

    pub fn finish(&mut self, claim: &ViewerRepair) -> bool {
        self.owns(claim) && self.flights.release(&claim.employee, claim.generation)
    }

    pub fn clear_retry(&mut self, employee: &[u16]) {
        self.retries.remove(employee);
    }

    pub fn begin_sweep(&mut self, employees: &[Vec<u16>]) -> Option<ViewerRepairSweep> {
        if self.sweep.is_some() {
            return None;
        }
        let start = self
            .last_automatic
            .as_ref()
            .and_then(|last| employees.iter().position(|id| id == last))
            .map_or(0, |index| index + 1);
        let identity = Arc::new(());
        self.sweep = Some(Sweep {
            identity: Arc::clone(&identity),
            admitted: false,
        });
        Some(ViewerRepairSweep {
            identity,
            indices: (start..employees.len()).chain(0..start).collect(),
        })
    }

    pub fn sweep_used(&self, sweep: &ViewerRepairSweep) -> bool {
        self.sweep
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(&active.identity, &sweep.identity) || active.admitted)
    }

    pub fn finish_sweep(&mut self, sweep: &ViewerRepairSweep) -> bool {
        if self
            .sweep
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(&active.identity, &sweep.identity))
        {
            self.sweep = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &[u16] = &[65];
    const SECOND: &[u16] = &[66];
    const ORIGINAL: &[u16] = &[1, 0xD800];
    const REPLACEMENT: &[u16] = &[1, 0xFFFD];

    fn begin(scheduler: &mut ViewerRepairs, id: &[u16], binding: &[u16], now: f64) -> ViewerRepair {
        scheduler
            .begin(id.to_vec(), binding.to_vec(), true, now)
            .ok()
            .unwrap()
    }

    #[test]
    fn backoff_is_capped_and_does_not_cross_binding_revisions() {
        let mut scheduler = ViewerRepairs::default();
        let mut time = 100.;
        for (count, delay) in (1..=6).zip(BACKOFF_MS.into_iter().chain([60_000.])) {
            let claim = begin(&mut scheduler, FIRST, ORIGINAL, time);
            assert!(scheduler.finish(&claim));
            let status = scheduler.status(FIRST, ORIGINAL, time);
            assert_eq!(status.attempts, count);
            assert_eq!(status.retry_after_ms, delay);
            assert_eq!(
                scheduler
                    .status(FIRST, ORIGINAL, time + delay - 0.5)
                    .retry_after_ms,
                1.
            );
            assert!(matches!(
                scheduler.begin(FIRST.to_vec(), ORIGINAL.to_vec(), true, time + delay - 0.5),
                Err(Refusal::Unavailable)
            ));
            time += delay;
        }
        assert_eq!(scheduler.status(FIRST, REPLACEMENT, time).attempts, 0);
        let replacement = begin(&mut scheduler, FIRST, REPLACEMENT, time - 1.);
        assert_eq!(scheduler.status(FIRST, REPLACEMENT, time).attempts, 1);
        assert!(scheduler.record(&replacement, "connected".into(), true));
        assert_eq!(scheduler.status(FIRST, REPLACEMENT, time).attempts, 0);
        assert_eq!(scheduler.status(FIRST, ORIGINAL, time).last_reason, None);
        assert!(scheduler.finish(&replacement));
    }

    #[test]
    fn manual_repair_bypasses_backoff_inside_one_exact_employee_slot() {
        let mut scheduler = ViewerRepairs::default();
        let earlier = begin(&mut scheduler, FIRST, ORIGINAL, 0.);
        assert!(matches!(
            scheduler.begin(FIRST.to_vec(), REPLACEMENT.to_vec(), false, 1.),
            Err(Refusal::Busy)
        ));
        assert!(scheduler.record(&earlier, "readiness-unconfirmed".into(), false));
        assert!(scheduler.finish(&earlier));
        let retry = scheduler
            .begin(FIRST.to_vec(), ORIGINAL.to_vec(), false, 1.)
            .ok()
            .unwrap();
        let mut other = ViewerRepairs::default();
        let foreign = begin(&mut other, FIRST, ORIGINAL, 1.);
        assert!(!scheduler.record(&foreign, "connected".into(), true));
        assert!(!scheduler.finish(&earlier));
        assert!(!scheduler.record(&earlier, "connected".into(), true));
        let status = scheduler.status(FIRST, ORIGINAL, 1.);
        assert!(status.connecting);
        assert_eq!(status.attempts, 2);
        assert_eq!(status.last_reason, Some("readiness-unconfirmed"));
        assert!(scheduler.finish(&retry));
    }

    #[test]
    fn each_sweep_advances_one_automatic_slot_even_after_an_error() {
        let mut scheduler = ViewerRepairs::default();
        let roster = [FIRST.to_vec(), SECOND.to_vec()];
        let first_sweep = scheduler.begin_sweep(&roster).unwrap();
        assert_eq!(first_sweep.indices(), &[0, 1]);
        assert!(scheduler.begin_sweep(&roster).is_none());
        let first = begin(&mut scheduler, FIRST, ORIGINAL, 0.);
        assert!(scheduler.finish(&first));
        assert!(scheduler.sweep_used(&first_sweep));
        assert!(matches!(
            scheduler.begin(SECOND.to_vec(), ORIGINAL.to_vec(), true, 0.),
            Err(Refusal::Unavailable)
        ));
        assert!(scheduler.finish_sweep(&first_sweep));
        let second_sweep = scheduler.begin_sweep(&roster).unwrap();
        assert_eq!(second_sweep.indices(), &[1, 0]);
        assert!(!scheduler.finish_sweep(&first_sweep));
        assert!(!scheduler.sweep_used(&second_sweep));
        let second = begin(&mut scheduler, SECOND, ORIGINAL, 0.);
        assert!(scheduler.finish(&second));
        assert!(scheduler.finish_sweep(&second_sweep));
    }
}
