//! A deletion selects the registration and transport before any earlier
//! employee, stop ledger or layout update can delay the request.
use super::{LiveSessions, SessionCleanup, SessionRegistration, SessionSubject, stop::SessionStop};
use crate::session_terminal::SessionTerminal;
use std::rc::Rc;

mod request;
pub use request::{DeletionRequest, DetachedDeletion, Disposition, ReviewedDeletion};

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
}

pub struct SelectedDeletion {
    registration: SessionRegistration,
    intent: DeletionIntent,
    stop: SessionStop,
}

impl LiveSessions {
    pub fn select_deletion(
        &self,
        subject: &SessionSubject,
        terminal: &SessionTerminal,
        intent: DeletionIntent,
        multiplexed: bool,
    ) -> Option<SelectedDeletion> {
        let registration = self.capture_registration(subject.session.id().to_vec())?;
        self.bind_deletion(registration, subject, terminal, intent, multiplexed)
    }

    fn bind_deletion(
        &self,
        registration: SessionRegistration,
        subject: &SessionSubject,
        terminal: &SessionTerminal,
        intent: DeletionIntent,
        multiplexed: bool,
    ) -> Option<SelectedDeletion> {
        let id = self.registered_id(&registration)?;
        let row = self.indices.get(id)?;
        if !Rc::ptr_eq(&subject.session, &row.session)
            || self.cleanup_pending(id)
            || !terminal.stop_available()
        {
            return None;
        }
        let stop = SessionStop::capture(subject, terminal, intent.killing(), multiplexed);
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
