//! A deletion selects the registration and transport before any earlier
//! employee, stop ledger or layout update can delay the request.
use super::{
    LiveSessions, SessionCleanup, SessionIdentity, SessionRegistration, stop::SessionStop,
};
use crate::session_terminal::{SessionTerminal, StopTarget, runtime::Runtime};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeletionIntent {
    Delete,
    Detach,
    BulkDelete,
    ReplaceEmployee,
}

impl DeletionIntent {
    pub fn killing(self) -> bool {
        self != Self::Detach
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::Delete | Self::Detach => "user_delete",
            Self::BulkDelete => "user_bulk_delete",
            Self::ReplaceEmployee => "employee_replaced",
        }
    }

    fn target(self, multiplexed: bool) -> StopTarget {
        if !self.killing() {
            StopTarget::Detach
        } else if multiplexed {
            StopTarget::Mux
        } else {
            StopTarget::Direct
        }
    }
}

pub struct SelectedDeletion {
    registration: SessionRegistration,
    intent: DeletionIntent,
    stop: SessionStop,
}

impl LiveSessions {
    pub fn select_deletion(
        &self,
        session: &Rc<SessionIdentity>,
        runtime: Rc<RefCell<Runtime>>,
        terminal: &SessionTerminal,
        intent: DeletionIntent,
        multiplexed: bool,
    ) -> Option<SelectedDeletion> {
        let row = self.indices.get(session.id())?;
        if !Rc::ptr_eq(session, &row.session) || !terminal.stop_available() {
            return None;
        }
        let registration = self.capture_registration(session.id().to_vec())?;
        let stop = SessionStop::capture(session, runtime, terminal, intent.target(multiplexed));
        Some(SelectedDeletion {
            registration,
            intent,
            stop,
        })
    }
}

impl SelectedDeletion {
    pub fn intent(&self) -> DeletionIntent {
        self.intent
    }

    /// Claiming the registration revokes a restore. Check the terminal first,
    /// so even that first effect cannot be spent against a successor.
    pub fn claim(
        self,
        live: &mut LiveSessions,
        terminal: &SessionTerminal,
    ) -> Option<(SessionCleanup, SessionStop)> {
        if !terminal.stop_available() || !self.stop.current(terminal) {
            return None;
        }
        let cleanup = live.claim_registered_cleanup(&self.registration, self.intent.killing())?;
        Some((cleanup, self.stop))
    }
}

#[cfg(test)]
mod tests;
