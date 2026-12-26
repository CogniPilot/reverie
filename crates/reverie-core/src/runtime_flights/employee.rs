//! One outstanding employee restart or wake per original session.
use super::RuntimeFlights;
use std::sync::Arc;

mod restart;
pub mod wake;
use restart::RestartIntent;
pub use restart::RestartRollback;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Restart,
    Wake,
}

enum Operation {
    Wake,
    Restart(RestartIntent),
}

impl Operation {
    fn kind(&self) -> Kind {
        match self {
            Self::Wake => Kind::Wake,
            Self::Restart(_) => Kind::Restart,
        }
    }
}

struct Flight {
    operation: Operation,
    cancelled: bool,
}

pub struct EmployeeRuntimeClaim {
    owner: Arc<()>,
    session: Vec<u16>,
    generation: u32,
    kind: Kind,
}

impl EmployeeRuntimeClaim {
    pub fn is_restart(&self) -> bool {
        self.kind == Kind::Restart
    }
}

#[derive(Default)]
pub struct EmployeeRuntimeFlights {
    owner: Arc<()>,
    flights: RuntimeFlights<Flight>,
}

impl EmployeeRuntimeFlights {
    pub fn begin_wake(&mut self, session: Vec<u16>) -> Option<EmployeeRuntimeClaim> {
        self.begin(session, Operation::Wake)
    }

    pub fn begin_restart(
        &mut self,
        session: Vec<u16>,
        desired_running: Option<bool>,
    ) -> Option<EmployeeRuntimeClaim> {
        self.begin(
            session,
            Operation::Restart(RestartIntent::new(desired_running)),
        )
    }

    fn begin(&mut self, session: Vec<u16>, operation: Operation) -> Option<EmployeeRuntimeClaim> {
        let kind = operation.kind();
        let generation = self.flights.claim(
            session.clone(),
            Flight {
                operation,
                cancelled: false,
            },
        )?;
        Some(self.receipt(session, generation, kind))
    }

    pub fn capture(&self, session: &[u16]) -> Option<EmployeeRuntimeClaim> {
        let generation = self.flights.current(session)?;
        let kind = self.flights.detail(session)?.operation.kind();
        Some(self.receipt(session.to_vec(), generation, kind))
    }

    fn receipt(&self, session: Vec<u16>, generation: u32, kind: Kind) -> EmployeeRuntimeClaim {
        EmployeeRuntimeClaim {
            owner: Arc::clone(&self.owner),
            session,
            generation,
            kind,
        }
    }

    fn owns(&self, claim: &EmployeeRuntimeClaim) -> bool {
        Arc::ptr_eq(&self.owner, &claim.owner)
            && self.flights.current(&claim.session) == Some(claim.generation)
    }

    pub fn occupied(&self, session: &[u16]) -> bool {
        self.flights.current(session).is_some()
    }

    pub fn has_restart(&self, session: &[u16]) -> bool {
        self.flights
            .detail(session)
            .is_some_and(|flight| flight.operation.kind() == Kind::Restart)
    }

    pub fn current(&self, claim: &EmployeeRuntimeClaim) -> bool {
        self.owns(claim)
            && self
                .flights
                .detail(&claim.session)
                .is_some_and(|flight| !flight.cancelled)
    }

    /// Cancellation revokes the claim while its operation retains the slot.
    pub fn cancel(&mut self, claim: &EmployeeRuntimeClaim) {
        if self.owns(claim) {
            self.cancel_session(&claim.session);
        }
    }

    pub fn cancel_session(&mut self, session: &[u16]) {
        if let Some(flight) = self.flights.detail_mut(session) {
            flight.cancelled = true;
        }
    }

    pub fn cancel_for_rebind(
        &mut self,
        session: &[u16],
        kept_restart: Option<&EmployeeRuntimeClaim>,
    ) {
        let kept = kept_restart.is_some_and(|claim| {
            claim.is_restart() && claim.session == session && self.owns(claim)
        });
        if !kept {
            self.cancel_session(session);
        }
    }

    pub fn finish(&mut self, claim: &EmployeeRuntimeClaim) -> bool {
        self.owns(claim) && self.flights.release(&claim.session, claim.generation)
    }

    fn restart(&self, claim: &EmployeeRuntimeClaim) -> Option<&RestartIntent> {
        if !self.current(claim) {
            return None;
        }
        match &self.flights.detail(&claim.session)?.operation {
            Operation::Restart(intent) => Some(intent),
            Operation::Wake => None,
        }
    }

    fn restart_mut(&mut self, claim: &EmployeeRuntimeClaim) -> Option<&mut RestartIntent> {
        if !self.current(claim) {
            return None;
        }
        match &mut self.flights.detail_mut(&claim.session)?.operation {
            Operation::Restart(intent) => Some(intent),
            Operation::Wake => None,
        }
    }

    pub fn restart_current(&self, claim: &EmployeeRuntimeClaim, running: Option<bool>) -> bool {
        self.restart(claim)
            .is_some_and(|intent| intent.current(running))
    }

    pub fn begin_restart_publication(&mut self, claim: &EmployeeRuntimeClaim) -> bool {
        self.restart_mut(claim)
            .is_some_and(RestartIntent::begin_publication)
    }

    pub fn restart_publication_current(
        &self,
        claim: &EmployeeRuntimeClaim,
        running: Option<bool>,
    ) -> bool {
        self.restart(claim)
            .is_some_and(|intent| intent.publication_current(running))
    }

    pub fn acknowledge_restart_publication(&mut self, claim: &EmployeeRuntimeClaim) -> bool {
        self.restart_mut(claim)
            .is_some_and(RestartIntent::acknowledge_publication)
    }

    pub fn restart_rollback_ready(&self, claim: &EmployeeRuntimeClaim) -> bool {
        self.restart(claim)
            .is_some_and(RestartIntent::rollback_ready)
    }

    pub fn begin_restart_rollback(
        &mut self,
        claim: &EmployeeRuntimeClaim,
        running: Option<bool>,
    ) -> Option<RestartRollback> {
        self.restart_mut(claim)?.begin_rollback(running)
    }

    pub fn restart_rollback_current(
        &self,
        claim: &EmployeeRuntimeClaim,
        running: Option<bool>,
    ) -> bool {
        self.restart(claim)
            .is_some_and(|intent| intent.rollback_current(running))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Vec<u16> {
        "employee-session".encode_utf16().collect()
    }

    #[test]
    fn cancelled_restart_excludes_wake_until_exact_release() {
        let id = session();
        let mut flights = EmployeeRuntimeFlights::default();
        let restart = flights.begin_restart(id.clone(), Some(false)).unwrap();
        let stop_receipt = flights.capture(&id).unwrap();
        flights.cancel(&stop_receipt);
        assert!(!flights.current(&restart));
        assert!(flights.has_restart(&id));
        assert!(flights.begin_wake(id.clone()).is_none());

        assert!(flights.finish(&restart));
        let wake = flights.begin_wake(id.clone()).unwrap();
        flights.cancel(&stop_receipt);
        assert!(!flights.finish(&restart));
        assert!(flights.current(&wake));
        assert!(!flights.has_restart(&id));
        assert!(flights.finish(&wake));
        assert!(!flights.occupied(&id));
    }

    #[test]
    fn only_the_original_restart_in_this_registry_survives_rebind() {
        let id = session();
        let mut flights = EmployeeRuntimeFlights::default();
        let mut foreign = EmployeeRuntimeFlights::default();
        let restart = flights.begin_restart(id.clone(), Some(false)).unwrap();
        let foreign_restart = foreign.begin_restart(id.clone(), Some(false)).unwrap();
        assert!(!flights.finish(&foreign_restart));
        flights.cancel_for_rebind(&id, Some(&restart));
        assert!(flights.current(&restart));
        flights.cancel_for_rebind(&id, Some(&foreign_restart));
        assert!(!flights.current(&restart));
        assert!(foreign.current(&foreign_restart));

        assert!(flights.finish(&restart));
        let wake = flights.begin_wake(id.clone()).unwrap();
        flights.cancel_for_rebind(&id, Some(&wake));
        assert!(!flights.current(&wake));
        assert!(flights.occupied(&id));
    }
}
