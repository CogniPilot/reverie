//! A one-use durable restart publication and its original stopped intent.

#[derive(PartialEq, Eq)]
enum Phase {
    Ready,
    Publishing,
    Committed,
    Restoring,
}

pub(super) struct RestartIntent {
    desired_running: Option<bool>,
    phase: Phase,
}

pub struct RestartRollback {
    pub desired_running: Option<bool>,
}

impl RestartIntent {
    pub(super) fn new(desired_running: Option<bool>) -> Self {
        Self {
            desired_running,
            phase: Phase::Ready,
        }
    }

    pub(super) fn current(&self, running: Option<bool>) -> bool {
        match self.phase {
            Phase::Ready | Phase::Publishing => running == self.desired_running,
            Phase::Committed => running == Some(true),
            Phase::Restoring => false,
        }
    }

    pub(super) fn begin_publication(&mut self) -> bool {
        self.transition(Phase::Ready, Phase::Publishing)
    }

    pub(super) fn publication_current(&self, running: Option<bool>) -> bool {
        self.phase == Phase::Publishing && running == self.desired_running
    }

    pub(super) fn acknowledge_publication(&mut self) -> bool {
        self.transition(Phase::Publishing, Phase::Committed)
    }

    pub(super) fn rollback_ready(&self) -> bool {
        self.phase == Phase::Committed
    }

    pub(super) fn begin_rollback(&mut self, running: Option<bool>) -> Option<RestartRollback> {
        (running == Some(true) && self.transition(Phase::Committed, Phase::Restoring)).then_some(
            RestartRollback {
                desired_running: self.desired_running,
            },
        )
    }

    pub(super) fn rollback_current(&self, running: Option<bool>) -> bool {
        self.phase == Phase::Restoring && running == Some(true)
    }

    fn transition(&mut self, from: Phase, next: Phase) -> bool {
        if self.phase != from {
            return false;
        }
        self.phase = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::runtime_flights::employee::EmployeeRuntimeFlights;

    #[test]
    fn only_committed_publication_can_restore_the_original_optional_intent() {
        let mut flights = EmployeeRuntimeFlights::default();
        let claim = flights.begin_restart(vec![1], None).unwrap();
        assert!(flights.restart_current(&claim, None));
        assert!(!flights.acknowledge_restart_publication(&claim));
        assert!(flights.begin_restart_publication(&claim));
        assert!(!flights.begin_restart_publication(&claim));
        assert!(!flights.restart_rollback_ready(&claim));
        assert!(flights.restart_publication_current(&claim, None));
        assert!(!flights.restart_publication_current(&claim, Some(false)));
        assert!(flights.begin_restart_rollback(&claim, Some(true)).is_none());
        assert!(flights.acknowledge_restart_publication(&claim));
        assert!(flights.restart_rollback_ready(&claim));
        assert!(!flights.acknowledge_restart_publication(&claim));
        assert!(flights.restart_current(&claim, Some(true)));
        assert!(!flights.restart_publication_current(&claim, None));
        assert!(
            flights
                .begin_restart_rollback(&claim, Some(false))
                .is_none()
        );
        let rollback = flights.begin_restart_rollback(&claim, Some(true)).unwrap();
        assert_eq!(rollback.desired_running, None);
        assert!(flights.restart_rollback_current(&claim, Some(true)));
        assert!(flights.begin_restart_rollback(&claim, Some(true)).is_none());
        assert!(!flights.restart_current(&claim, Some(true)));
    }

    #[test]
    fn cancellation_between_draft_and_ack_revokes_the_same_restart() {
        let session = vec![2];
        let mut flights = EmployeeRuntimeFlights::default();
        let claim = flights.begin_restart(session.clone(), Some(false)).unwrap();
        assert!(flights.begin_restart_publication(&claim));
        flights.cancel_session(&session);
        assert!(!flights.restart_publication_current(&claim, Some(false)));
        assert!(!flights.acknowledge_restart_publication(&claim));
        assert!(flights.begin_restart_rollback(&claim, Some(true)).is_none());
        assert!(flights.finish(&claim));
        let fresh = flights.begin_restart(session, Some(false)).unwrap();
        assert!(flights.restart_current(&fresh, Some(false)));
        assert!(!flights.begin_restart_publication(&claim));
    }
}
