//! Process-local dispatch admission for one employee recovery attempt.

use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Phase {
    #[default]
    Staged,
    Armed,
    Observed,
    Held,
    Refused,
}

impl Phase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Armed => "armed",
            Self::Observed => "observed",
            Self::Held => "held",
            Self::Refused => "refused",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Publication {
    #[default]
    Unconfirmed,
    RetainedObservation,
    Acknowledged,
}

#[derive(Debug, Default)]
enum StoppedRetirement {
    #[default]
    Uncaptured,
    Captured(Arc<()>),
    Fenced(Arc<()>),
    Released,
}

#[derive(Debug, Default)]
pub struct DispatchGate {
    phase: Phase,
    publication: Publication,
    issued: bool,
    identity: Arc<()>,
    session: Option<Arc<()>>,
    retirement: StoppedRetirement,
}

impl DispatchGate {
    pub const fn phase(&self) -> Phase {
        self.phase
    }

    pub const fn issued(&self) -> bool {
        self.issued
    }

    pub fn acknowledged(&self) -> bool {
        self.publication == Publication::Acknowledged
    }

    pub fn retained_observation(&self) -> bool {
        self.publication == Publication::RetainedObservation
    }

    pub fn acknowledge_publication(&mut self) -> bool {
        self.arm(Publication::Acknowledged)
    }

    pub fn arm_retained_observation(&mut self) -> bool {
        self.arm(Publication::RetainedObservation)
    }

    pub fn allows_continuation(&self, observation: bool) -> bool {
        !matches!(self.phase, Phase::Staged | Phase::Refused)
            && (observation || self.acknowledged())
    }

    pub fn arm_continuation(&mut self, parent: &Self, observation: bool) -> bool {
        parent.allows_continuation(observation) && self.arm(parent.publication)
    }

    fn arm(&mut self, publication: Publication) -> bool {
        if self.phase != Phase::Staged {
            return false;
        }
        self.publication = publication;
        self.phase = Phase::Armed;
        true
    }

    pub fn claim_dispatch(&mut self, observation: bool) -> bool {
        if self.phase != Phase::Armed || self.issued || (!observation && !self.acknowledged()) {
            return false;
        }
        self.issued = true;
        true
    }

    pub fn mark_observed(&mut self) -> bool {
        if matches!(self.phase, Phase::Staged | Phase::Refused) {
            return false;
        }
        self.phase = Phase::Observed;
        true
    }

    pub fn refuse_unissued(&mut self) -> bool {
        if self.issued {
            return false;
        }
        self.phase = Phase::Refused;
        true
    }

    pub fn hold(&mut self) {
        self.phase = Phase::Held;
    }
}

/// Owns the provider admission hold for the lifetime of a Session.
#[derive(Debug, Default)]
pub struct SessionRecovery {
    identity: Arc<()>,
    owner: Option<Arc<()>>,
    provider: Arc<()>,
}

impl SessionRecovery {
    pub const fn held(&self) -> bool {
        self.owner.is_some()
    }

    pub fn owns(&self, original: &DispatchGate) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(owner, &original.identity))
    }

    pub fn retain(&mut self, original: &mut DispatchGate) -> bool {
        if self.owns(original) {
            return true;
        }
        if self.held()
            || matches!(original.phase, Phase::Refused)
            || matches!(original.retirement, StoppedRetirement::Released)
            || original
                .session
                .as_ref()
                .is_some_and(|session| !Arc::ptr_eq(session, &self.identity))
        {
            return false;
        }
        original.session = Some(Arc::clone(&self.identity));
        self.owner = Some(Arc::clone(&original.identity));
        true
    }

    pub fn release_refused(&mut self, original: &DispatchGate) -> bool {
        if !self.owns(original)
            || original.issued
            || original.phase != Phase::Refused
            || !matches!(original.retirement, StoppedRetirement::Uncaptured)
        {
            return false;
        }
        self.owner = None;
        true
    }

    /// A diagnostic may survive several different holds. A stopped proof
    /// belongs to the provider state that existed at its first capture.
    pub(crate) fn replace_provider_hold(&mut self) {
        if self.held() {
            self.provider = Arc::default();
        }
    }

    pub fn capture_stopped(&self, original: &mut DispatchGate) -> bool {
        if !self.owns(original) {
            return false;
        }
        if matches!(original.retirement, StoppedRetirement::Uncaptured) {
            original.retirement = StoppedRetirement::Captured(Arc::clone(&self.provider));
        }
        self.stopped_current(original)
    }

    pub fn stopped_current(&self, original: &DispatchGate) -> bool {
        let provider = match &original.retirement {
            StoppedRetirement::Captured(value) | StoppedRetirement::Fenced(value) => value,
            StoppedRetirement::Uncaptured | StoppedRetirement::Released => return false,
        };
        self.owns(original) && Arc::ptr_eq(provider, &self.provider)
    }

    pub fn fence_stopped(&self, original: &mut DispatchGate) -> bool {
        if !self.stopped_current(original) {
            return false;
        }
        original.retirement = StoppedRetirement::Fenced(Arc::clone(&self.provider));
        true
    }

    pub fn stopped_release_admitted(&self, original: &DispatchGate) -> bool {
        matches!(original.retirement, StoppedRetirement::Fenced(_))
            && self.stopped_current(original)
    }

    pub fn release_stopped(&mut self, original: &mut DispatchGate) -> bool {
        if !self.stopped_release_admitted(original) {
            return false;
        }
        original.retirement = StoppedRetirement::Released;
        self.owner = None;
        true
    }

    pub fn stopped_released(&self, original: &DispatchGate) -> bool {
        matches!(original.retirement, StoppedRetirement::Released)
            && original
                .session
                .as_ref()
                .is_some_and(|session| Arc::ptr_eq(session, &self.identity))
    }
}

#[cfg(test)]
mod tests {
    use super::{DispatchGate, Phase, SessionRecovery};

    #[test]
    fn publication_arms_only_one_effect_and_a_hold_cannot_rearm_it() {
        let mut gate = DispatchGate::default();
        assert!(!gate.claim_dispatch(false));
        assert!(gate.acknowledge_publication());
        assert!(gate.claim_dispatch(false));
        assert!(!gate.claim_dispatch(false));
        assert!(!gate.refuse_unissued());
        gate.hold();
        assert!(!gate.acknowledge_publication());
        assert!(!gate.claim_dispatch(true));
        assert!(gate.mark_observed());
        assert_eq!(gate.phase(), Phase::Observed);
        assert!(gate.issued());
    }

    #[test]
    fn observations_of_retained_and_unconfirmed_rows_cannot_dispatch_an_effect() {
        let mut retained = DispatchGate::default();
        assert!(retained.arm_retained_observation());
        let mut uncertain = DispatchGate::default();
        uncertain.hold();

        for parent in [&retained, &uncertain] {
            let mut observer = DispatchGate::default();
            assert!(!observer.arm_continuation(parent, false));
            assert!(observer.arm_continuation(parent, true));
            assert!(!observer.acknowledged());
            assert!(!observer.claim_dispatch(false));
            assert!(observer.claim_dispatch(true));
            assert!(!observer.claim_dispatch(true));
        }
    }

    #[test]
    fn refused_and_unpublished_attempts_do_not_admit_a_continuation() {
        let mut parent = DispatchGate::default();
        let mut next = DispatchGate::default();
        assert!(!next.arm_continuation(&parent, true));
        assert!(parent.refuse_unissued());
        assert!(!next.arm_continuation(&parent, true));

        let mut parent = DispatchGate::default();
        assert!(parent.acknowledge_publication());
        assert!(next.arm_continuation(&parent, false));
        assert!(next.claim_dispatch(false));
        assert!(!next.arm_continuation(&parent, false));
    }

    #[test]
    fn stopped_retirement_publishes_only_for_the_original_session_and_owner() {
        let mut session = SessionRecovery::default();
        let mut other = SessionRecovery::default();
        let mut original = DispatchGate::default();
        let mut replacement = DispatchGate::default();
        assert!(session.retain(&mut original));
        assert!(session.retain(&mut original));
        assert!(!other.retain(&mut original));
        assert!(!session.retain(&mut replacement));
        assert!(!session.capture_stopped(&mut replacement));
        assert!(!session.fence_stopped(&mut original));
        assert!(!session.release_stopped(&mut original));
        assert!(session.capture_stopped(&mut original));
        assert!(!other.fence_stopped(&mut original));
        assert!(!session.release_stopped(&mut original));
        assert!(session.fence_stopped(&mut original));
        assert!(session.release_stopped(&mut original));
        assert!(session.stopped_released(&original));
        assert!(!other.stopped_released(&original));
        assert!(!session.retain(&mut original));
        assert!(session.retain(&mut replacement));
        assert!(!session.release_stopped(&mut original));
        assert!(session.held());
    }

    #[test]
    fn unissued_refusal_clears_only_its_original_hold() {
        let mut session = SessionRecovery::default();
        let mut original = DispatchGate::default();
        let mut unrelated = DispatchGate::default();
        assert!(session.retain(&mut original));
        assert!(unrelated.refuse_unissued());
        assert!(!session.release_refused(&unrelated));
        assert!(!session.release_refused(&original));
        assert!(original.refuse_unissued());
        assert!(session.release_refused(&original));
        assert!(!session.held());
        assert!(!session.stopped_released(&original));
    }
}
