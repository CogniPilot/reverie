//! Process-local ownership of a plan move step. The journal and caller's
//! authenticated scope are still checked independently at each effect.
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Default)]
pub struct Activity(Arc<Mutex<HashMap<String, Step>>>);

struct Step {
    employee: String,
    stage: Stage,
    ticket: Arc<AtomicBool>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Stage {
    Intent,
    Preparing,
    Running,
    Settling,
}

pub struct Lease {
    owner: Activity,
    id: String,
    ticket: Arc<AtomicBool>,
    driving: AtomicBool,
    retrying: AtomicBool,
}

pub struct Driver<'lease> {
    lease: &'lease Lease,
    reservation: &'lease AtomicBool,
}

impl Activity {
    fn steps(&self) -> MutexGuard<'_, HashMap<String, Step>> {
        self.0.lock().expect("plan move activity lock")
    }

    pub fn reserve(&self, id: String, employee: String, preparing: bool) -> Option<Lease> {
        let mut steps = self.steps();
        if preparing && taking_laptop(&steps, &employee, None) {
            return None;
        }
        let Entry::Vacant(entry) = steps.entry(id.clone()) else {
            return None;
        };
        let ticket = Arc::new(AtomicBool::new(false));
        entry.insert(Step {
            employee,
            stage: if preparing {
                Stage::Preparing
            } else {
                Stage::Intent
            },
            ticket: ticket.clone(),
        });
        Some(Lease {
            owner: self.clone(),
            id,
            ticket,
            driving: AtomicBool::new(false),
            retrying: AtomicBool::new(false),
        })
    }

    pub fn busy(&self, id: &str) -> bool {
        self.steps().contains_key(id)
    }

    pub fn running(&self, id: &str) -> bool {
        self.steps()
            .get(id)
            .is_some_and(|step| step.stage == Stage::Running)
    }

    pub fn any(&self) -> bool {
        !self.steps().is_empty()
    }

    /// A preparation may recheck its own disjoint-generation proof. Other
    /// preparations and active flights still exclude that observation.
    pub fn taking_laptop(&self, employee: &str, own_preparation: Option<&str>) -> bool {
        taking_laptop(&self.steps(), employee, own_preparation)
    }
}

fn taking_laptop(
    steps: &HashMap<String, Step>,
    employee: &str,
    own_preparation: Option<&str>,
) -> bool {
    steps.iter().any(|(id, step)| {
        step.employee == employee
            && match step.stage {
                Stage::Preparing => Some(id.as_str()) != own_preparation,
                Stage::Running => true,
                Stage::Intent | Stage::Settling => false,
            }
    })
}

impl Lease {
    /// An ordinary close leaves a completed flight's read-only view valid.
    /// A takeover invalidates the former ticket even for those reads.
    pub fn revoked(&self) -> bool {
        self.ticket.load(Ordering::Acquire)
    }

    pub fn current(&self) -> bool {
        self.owner
            .steps()
            .get(&self.id)
            .is_some_and(|step| self.owns(step))
    }

    pub fn start(&self) -> Option<Self> {
        self.transition(Stage::Running, |stage| {
            matches!(stage, Stage::Preparing | Stage::Intent)
        })
    }

    /// Allow only one dispatcher on the ticket that owns the running move.
    pub fn drive(&self) -> Option<Driver<'_>> {
        self.reserve_driver(&self.driving, |step| step.stage == Stage::Running)
    }

    /// One retry driver may own a running ticket while its individual flights
    /// acquire their separate effect dispatcher.
    pub fn drive_retries(&self) -> Option<Driver<'_>> {
        self.reserve_driver(&self.retrying, |step| step.stage == Stage::Running)
    }

    pub fn prepare(&self, id: &str, employee: &str) -> Option<Driver<'_>> {
        self.reserve_driver(&self.driving, |step| {
            step.stage == Stage::Preparing && self.id == id && step.employee == employee
        })
    }

    fn reserve_driver<'a>(
        &'a self,
        reservation: &'a AtomicBool,
        accepts: impl FnOnce(&Step) -> bool,
    ) -> Option<Driver<'a>> {
        let steps = self.owner.steps();
        let step = steps.get(&self.id)?;
        if !self.owns(step) || !accepts(step) {
            return None;
        }
        reservation
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(Driver {
            lease: self,
            reservation,
        })
    }

    /// Revoke an expired flight while keeping the move busy until its hold is
    /// published. The expired flight cannot release the new lease.
    pub fn settle(&self) -> Option<Self> {
        self.transition(Stage::Settling, |stage| stage == Stage::Running)
    }

    fn transition(&self, stage: Stage, from: impl FnOnce(Stage) -> bool) -> Option<Self> {
        let mut steps = self.owner.steps();
        let step = steps.get_mut(&self.id)?;
        if !self.owns(step) || !from(step.stage) {
            return None;
        }
        let ticket = Arc::new(AtomicBool::new(false));
        step.stage = stage;
        step.ticket = ticket.clone();
        self.ticket.store(true, Ordering::Release);
        Some(Self {
            owner: self.owner.clone(),
            id: self.id.clone(),
            ticket,
            driving: AtomicBool::new(false),
            retrying: AtomicBool::new(false),
        })
    }

    pub fn close(&self) {
        if let Entry::Occupied(entry) = self.owner.steps().entry(self.id.clone())
            && self.owns(entry.get())
        {
            entry.remove();
        }
    }

    fn owns(&self, step: &Step) -> bool {
        Arc::ptr_eq(&self.ticket, &step.ticket)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.close();
    }
}

impl Driver<'_> {
    pub fn current(&self) -> bool {
        self.lease.current()
    }
}

impl Drop for Driver<'_> {
    fn drop(&mut self) {
        self.reservation.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests;
