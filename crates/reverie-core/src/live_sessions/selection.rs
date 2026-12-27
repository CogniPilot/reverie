//! Assignment and provider selection follow one terminal through every queued effect.
//! Only the Office thread owns mutable session data. Drivers that cross the
//! executor boundary carry a read-only observation of each revision.
use super::{RestoreClaim, SessionIdentity};
use crate::session_terminal::runtime::{Runtime, RuntimeGeneration};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Default)]
pub(crate) struct Revision(Arc<AtomicBool>);

impl Revision {
    pub(crate) fn replace(&mut self) {
        self.0.store(true, Ordering::Release);
        *self = Self::default();
    }

    pub(crate) fn current(&self) -> bool {
        !self.0.load(Ordering::Acquire)
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

pub struct SessionSubject {
    pub(super) session: Rc<SessionIdentity>,
    runtime: Rc<RefCell<Runtime>>,
}

#[derive(Clone)]
pub(crate) struct SessionSelection {
    assignment: Revision,
    runtime: RuntimeGeneration,
}

impl SessionSubject {
    pub fn new(session: Rc<SessionIdentity>, runtime: Rc<RefCell<Runtime>>) -> Self {
        Self { session, runtime }
    }

    /// The restore claim and the destination runtime come from the same terminal.
    pub fn reserve_restore(&self) -> (RestoreClaim, Rc<RefCell<Runtime>>) {
        (self.session.reserve_restore(), Rc::clone(&self.runtime))
    }

    pub(crate) fn select(&self) -> SessionSelection {
        SessionSelection {
            assignment: self.session.owner_revision(),
            runtime: self.runtime.borrow().generation(),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self::new(
            super::test_session(vec![1]),
            Rc::new(RefCell::new(Runtime::new(vec![1], false, None))),
        )
    }
}

impl SessionSelection {
    pub(crate) fn current(&self) -> bool {
        self.assignment.current() && self.runtime.current()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        provider_hooks::{Authority, Configuration, WorkspacePreparation},
        session_terminal::{PanePlacement, SessionTerminal},
    };

    #[test]
    fn runtime_rollback_revokes_copied_permits_even_with_the_same_owner_and_mode() {
        let subject = SessionSubject::fixture();
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let permit = terminal.begin_session_lifecycle(&subject).unwrap();
        let copy = permit.clone();
        let saved = subject.runtime.borrow().snapshot();
        subject.session.set_owner(None);
        assert!(terminal.lifecycle_current(&permit));
        assert!(subject.runtime.borrow_mut().restore(&saved));
        assert!(!terminal.lifecycle_current(&copy));
        assert!(!terminal.finish_lifecycle(&permit, 20.));
        assert!(!terminal.lifecycle_in_flight());
        assert_eq!(terminal.started_at(), 0.);
        let fresh = terminal.begin_session_lifecycle(&subject).unwrap();
        assert!(!terminal.finish_lifecycle(&copy, 25.));
        assert!(terminal.finish_lifecycle(&fresh, 30.));
        assert_eq!(terminal.started_at(), 30.);
    }

    #[test]
    fn an_owner_round_trip_revokes_both_drivers_without_losing_preparation() {
        let subject = SessionSubject::fixture();
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let permit = terminal.begin_session_lifecycle(&subject).unwrap();
        let mut office = Authority::default();
        let receipt = WorkspacePreparation::new(vec![42], Configuration::Prepared);
        office.retain_workspace_preparation(Some(&receipt));
        let mut stale = office.begin_workspace_start(&subject, true).unwrap();
        subject.session.set_owner(Some(vec![7]));
        subject.session.set_owner(None);
        assert!(!terminal.lifecycle_current(&permit));
        assert!(!office.workspace_start_current(&stale, false));
        assert!(!office.configure_prepared_workspace_start(&mut stale, &[42]));
        assert!(!office.retire_workspace_start(&mut stale));
        assert!(office.finish_workspace_start(&stale));
        let mut fresh = office.begin_workspace_start(&subject, true).unwrap();
        assert!(office.configure_prepared_workspace_start(&mut fresh, &[42]));
        assert_eq!(
            office.workspace_start_configuration(&fresh),
            Some(Configuration::Prepared)
        );
        assert!(office.finish_workspace_start(&fresh));
    }

    #[test]
    fn identical_reselection_revokes_the_remaining_provider_preparation() {
        let subject = SessionSubject::fixture();
        let mut office = Authority::default();
        let mut start = office.begin_workspace_start(&subject, true).unwrap();
        let driver = office.reserve_workspace_preparation(&mut start).unwrap();
        let mut turns = driver.take_turns().unwrap();
        assert!(office.authorize_workspace_preparation(&mut start, &turns.next().unwrap(), true));
        subject.runtime.borrow_mut().select(vec![1], false);
        assert!(!office.authorize_workspace_preparation(&mut start, &turns.next().unwrap(), true));
        assert!(!office.workspace_start_current(&start, false));
        assert!(office.finish_workspace_start(&start));
    }
}
