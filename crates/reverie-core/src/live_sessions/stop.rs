//! A stop belongs to the original assignment, runtime, provider and transport.
//! Natural exit is allowed. Replacing even a short-lived client or provider
//! revokes both pending and active stops.
use super::{Revision, SessionIdentity, SessionSelection, SessionSubject};
use crate::provider_hooks::Authority;
use crate::session_terminal::{
    PaneStop, SessionTerminal, StopClient, StopClientEffect, StopMuxEffect, StopMuxObservation,
    StopMuxOutcome, StopRequest, StopTarget, TransportCapture,
};
use std::rc::Rc;

mod candidate;
pub use candidate::{CandidateClient, CandidateError, CandidateMux};

enum Phase {
    Captured,
    Active(PaneStop),
    Released,
}

/// Capture before asking a transport adapter for observations. Any callback
/// that replaces the provider during that lookup revokes this selection.
pub struct StopSelection {
    session: Rc<SessionIdentity>,
    selection: SessionSelection,
    provider: Revision,
    transport: TransportCapture,
}

impl StopSelection {
    pub fn capture(subject: &SessionSubject, terminal: &SessionTerminal) -> Self {
        Self {
            session: Rc::clone(&subject.session),
            selection: subject.select(),
            provider: subject.provider_revision(),
            transport: terminal.capture_transport(),
        }
    }

    fn current(&self) -> bool {
        self.selection.current() && self.provider.current()
    }

    fn into_stop(self, target: StopTarget) -> SessionStop {
        SessionStop {
            original: self,
            target,
            phase: Phase::Captured,
        }
    }
}

pub struct SessionStop {
    original: StopSelection,
    target: StopTarget,
    phase: Phase,
}

#[derive(Debug, PartialEq, Eq)]
pub enum StopError {
    SessionChanged,
    InProgress,
    OutOfOrder,
    Unconfirmed,
    CandidateRemains,
}

impl SessionStop {
    pub fn capture(
        subject: &SessionSubject,
        terminal: &SessionTerminal,
        killing: bool,
        multiplexed: bool,
    ) -> Self {
        let target = if !killing {
            StopTarget::Detach
        } else if multiplexed {
            StopTarget::Mux
        } else {
            StopTarget::Direct
        };
        StopSelection::capture(subject, terminal).into_stop(target)
    }

    pub fn is_candidate(&self) -> bool {
        self.target.candidate_client().is_some()
    }

    pub fn killing(&self) -> bool {
        self.target.killing()
    }

    pub fn current(&self, terminal: &SessionTerminal) -> bool {
        self.original.current()
            && (!self.is_candidate() || terminal.owns_candidate_transport())
            && match &self.phase {
                Phase::Captured => terminal.capture_current(&self.original.transport),
                Phase::Active(claim) => terminal.stop_current(claim),
                Phase::Released => false,
            }
    }

    pub fn begin(
        &mut self,
        terminal: &mut SessionTerminal,
        hooks: &mut Authority,
        client: StopClient,
    ) -> Result<(), StopError> {
        if !self.current(terminal)
            || !self.original.provider.same(&hooks.provider_revision())
            || self
                .target
                .candidate_client()
                .is_some_and(|original| original != client)
        {
            return Err(StopError::SessionChanged);
        }
        if !matches!(self.phase, Phase::Captured) {
            return Err(StopError::InProgress);
        }
        let request = StopRequest {
            client,
            target: self.target,
        };
        let claim = terminal.begin_stop(request).ok_or(StopError::InProgress)?;
        // Retire the selected provider without crossing a callback boundary.
        // Only this stop may follow the fence it just established.
        self.original.provider = hooks.fence_for_stop();
        self.phase = Phase::Active(claim);
        Ok(())
    }

    fn active(&self, terminal: &SessionTerminal) -> Result<&PaneStop, StopError> {
        if !self.current(terminal) {
            return Err(StopError::SessionChanged);
        }
        match &self.phase {
            Phase::Active(claim) => Ok(claim),
            _ => Err(StopError::OutOfOrder),
        }
    }

    pub fn take_client(
        &self,
        terminal: &mut SessionTerminal,
    ) -> Result<StopClientEffect, StopError> {
        let claim = self.active(terminal)?;
        terminal
            .take_stop_client(claim)
            .ok_or(StopError::OutOfOrder)
    }

    pub fn settle_client(
        &self,
        terminal: &mut SessionTerminal,
    ) -> Result<StopMuxEffect, StopError> {
        let claim = self.active(terminal)?;
        terminal
            .settle_stop_client(claim)
            .ok_or(StopError::OutOfOrder)
    }

    pub fn settle_mux(
        &self,
        terminal: &mut SessionTerminal,
        observation: StopMuxObservation,
    ) -> Result<(), StopError> {
        let claim = self.active(terminal)?;
        match terminal.settle_stop_mux(claim, observation) {
            Some(StopMuxOutcome::Confirmed) => {
                self.original.session.clear_children();
                Ok(())
            }
            Some(StopMuxOutcome::CandidateRemains) => Err(StopError::CandidateRemains),
            Some(StopMuxOutcome::Unconfirmed) => Err(StopError::Unconfirmed),
            None => Err(StopError::OutOfOrder),
        }
    }

    /// Releasing the reservation is safe even after revocation. It cannot advance
    /// the teardown or remove a different terminal's active stop.
    pub fn finish(&mut self, terminal: &mut SessionTerminal) -> bool {
        let Phase::Active(claim) = &self.phase else {
            return false;
        };
        if !terminal.finish_stop(claim) {
            return false;
        }
        self.phase = Phase::Released;
        true
    }
}

#[cfg(test)]
mod tests;
