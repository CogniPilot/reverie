//! A captured teardown may affect only the same assignment, runtime and client.
//! The client can exit naturally. Binding even a short-lived replacement revokes
//! the capture, as does another start or stop on the terminal.
use super::{Assignment, SessionIdentity};
use crate::session_terminal::{
    PaneStop, SessionTerminal, StopCapture, StopClient, StopClientEffect, StopMuxEffect,
    StopMuxOutcome, StopRequest, StopTarget,
    runtime::{Runtime, RuntimeGeneration},
};
use std::{cell::RefCell, rc::Rc};

enum Phase {
    Captured(StopCapture),
    Active(PaneStop),
    Released,
}

pub struct SessionStop {
    assignment: Assignment,
    runtime: Rc<RefCell<Runtime>>,
    generation: RuntimeGeneration,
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
        session: &Rc<SessionIdentity>,
        runtime: Rc<RefCell<Runtime>>,
        terminal: &SessionTerminal,
        target: StopTarget,
    ) -> Self {
        let generation = runtime.borrow().generation();
        Self {
            assignment: session.assignment(),
            runtime,
            generation,
            target,
            phase: Phase::Captured(terminal.capture_stop()),
        }
    }

    pub fn is_candidate(&self) -> bool {
        self.target.is_candidate()
    }

    pub fn current(&self, terminal: &SessionTerminal) -> bool {
        self.assignment.current()
            && self.runtime.borrow().generation_current(&self.generation)
            && match &self.phase {
                Phase::Captured(capture) => terminal.capture_current(capture),
                Phase::Active(claim) => terminal.stop_current(claim),
                Phase::Released => false,
            }
    }

    pub fn begin(
        &mut self,
        terminal: &mut SessionTerminal,
        client: StopClient,
    ) -> Result<(), StopError> {
        if !self.current(terminal) {
            return Err(StopError::SessionChanged);
        }
        if !matches!(self.phase, Phase::Captured(_)) {
            return Err(StopError::InProgress);
        }
        let request = StopRequest {
            client,
            target: self.target,
        };
        let claim = terminal.begin_stop(request).ok_or(StopError::InProgress)?;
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
        killed: bool,
        registered: bool,
    ) -> Result<(), StopError> {
        let claim = self.active(terminal)?;
        match terminal.settle_stop_mux(claim, killed, registered) {
            Some(StopMuxOutcome::Confirmed) => {
                self.assignment.clear_children();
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
