//! Recovery must still identify the issued launch after its terminal exits.
//! A later preparation can coexist with it until the new writer claim succeeds.
use super::{Denial, Origin, Publication, Revision, SessionSelection, SessionSubject};
use std::{
    cell::{RefCell, RefMut},
    num::NonZeroU32,
    rc::Rc,
};

#[derive(Default)]
struct Slots {
    pending: Option<NonZeroU32>,
    issued: Option<NonZeroU32>,
    revision: Revision,
}

#[derive(Clone, Default)]
pub(crate) struct LaunchSlots(Rc<RefCell<Slots>>);

/// Captures assignment, runtime and launch ownership independently of pane
/// liveness. Evidence for retirement never authorizes provider execution.
pub struct LaunchRetention {
    selection: SessionSelection,
    launches: Revision,
    owner: Option<Vec<u16>>,
    mode: Vec<u16>,
}

impl LaunchRetention {
    pub fn current(&self) -> bool {
        self.selection.current() && self.launches.current()
    }

    /// A newly authorized request can inspect the same operation after
    /// assignment metadata is restored. This is never a request permit.
    pub fn same_resource(&self, subject: &SessionSubject) -> bool {
        self.launches.same(&subject.launches.0.borrow().revision)
            && self.owner == subject.owner()
            && self.mode == subject.mode()
    }
}

impl SessionSubject {
    pub fn capture_launch_retention(&self) -> LaunchRetention {
        LaunchRetention {
            selection: self.select(),
            launches: self.launches.0.borrow().revision.clone(),
            owner: self.owner(),
            mode: self.mode(),
        }
    }

    /// Keys address console callbacks only. Neither a key nor a saved launch
    /// id can be used to stage, promote or restore a publication.
    pub fn pending_provider_launch(&self) -> Option<u32> {
        self.launches.0.borrow().pending.map(NonZeroU32::get)
    }

    pub fn issued_provider_launch(&self) -> Option<u32> {
        self.launches.0.borrow().issued.map(NonZeroU32::get)
    }

    pub fn retain_provider_launch(
        &self,
        launch: &mut Publication,
        pending_unresolved: bool,
    ) -> Result<Option<u32>, Denial> {
        launch.check_staged()?;
        let Origin::Session {
            registration,
            provider,
            ..
        } = &mut launch.origin
        else {
            return Err(Denial::Binding);
        };
        if !provider.current() {
            return Err(Denial::Binding);
        }
        registration.retain(&self.launches, pending_unresolved)
    }
}

// Publications can cross task boundaries. Only the Office keeps mutable slots.
pub(super) enum Registration {
    Proposed(Revision),
    Pending(Revision),
    Declined,
}

impl Registration {
    pub(super) fn new(subject: &SessionSubject) -> Self {
        Self::Proposed(subject.launches.0.borrow().revision.clone())
    }

    fn retain(&mut self, launches: &LaunchSlots, unresolved: bool) -> Result<Option<u32>, Denial> {
        let Self::Proposed(original) = self else {
            return Err(Denial::PreparationAttempted);
        };
        if !original.current() {
            return Err(Denial::Changed);
        }
        let mut slots = launches.0.borrow_mut();
        if !original.same(&slots.revision) {
            return Err(Denial::Binding);
        }
        if slots.pending != slots.issued && unresolved {
            *self = Self::Declined;
            return Ok(None);
        }
        let next = slots
            .pending
            .map_or(0, NonZeroU32::get)
            .checked_add(1)
            .and_then(NonZeroU32::new)
            .ok_or(Denial::Changed)?;
        slots.pending = Some(next);
        slots.revision.replace();
        *self = Self::Pending(slots.revision.clone());
        Ok(Some(next.get()))
    }

    pub(super) fn pending<'a>(
        &self,
        launches: &'a LaunchSlots,
    ) -> Result<PendingClaim<'a>, Denial> {
        let slots = launches.0.borrow_mut();
        match self {
            Self::Pending(original) if original.same(&slots.revision) => Ok(PendingClaim(slots)),
            _ => Err(Denial::Changed),
        }
    }
}

/// The writer claim holds the original selection until it fails or publishes.
pub(super) struct PendingClaim<'a>(RefMut<'a, Slots>);

impl PendingClaim<'_> {
    pub(super) fn publish(mut self) {
        self.0.issued = self.0.pending;
        self.0.revision.replace();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_shell_publication_can_cross_the_writer_task_boundary() {
        fn require_send<T: Send>(_: T) {}
        require_send(Publication::standalone_shell());
    }

    #[test]
    fn a_refused_or_superseded_proposal_never_reenters_the_pending_slot() {
        let session = SessionSubject::fixture();
        let foreign = SessionSubject::fixture();
        let mut first = Publication::for_session(&session);
        let mut concurrent = Publication::for_session(&session);
        assert_eq!(
            foreign.retain_provider_launch(&mut first, false),
            Err(Denial::Binding)
        );
        assert_eq!(
            session.retain_provider_launch(&mut first, false),
            Ok(Some(1))
        );
        let retained = session.capture_launch_retention();
        assert_eq!(
            session.retain_provider_launch(&mut concurrent, false),
            Err(Denial::Changed)
        );
        let mut declined = Publication::for_session(&session);
        assert_eq!(
            session.retain_provider_launch(&mut declined, true),
            Ok(None)
        );
        assert_eq!(
            session.retain_provider_launch(&mut declined, false),
            Err(Denial::PreparationAttempted)
        );
        assert!(retained.current());
        assert!(retained.same_resource(&session));
        assert!(!retained.same_resource(&foreign));
        let mut next = Publication::for_session(&session);
        assert_eq!(
            session.retain_provider_launch(&mut next, false),
            Ok(Some(2))
        );
        assert!(!retained.current());
        assert!(!retained.same_resource(&session));
        assert_eq!(
            session.retain_provider_launch(&mut first, false),
            Err(Denial::PreparationAttempted)
        );
        assert_eq!(session.pending_provider_launch(), Some(2));
        assert_eq!(session.issued_provider_launch(), None);
    }
}
