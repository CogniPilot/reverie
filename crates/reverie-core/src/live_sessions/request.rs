//! Bind one admitted caller and the maximum allowed effects to a live read.
//! A connection opened during cleanup stays read-only even if cleanup aborts.
use super::{Id, LiveSessions, SessionAccess, SessionRead};
use std::num::NonZeroU32;

#[derive(PartialEq, Eq)]
pub struct SessionCaller {
    pub username: Id,
    pub multi_user: bool,
    pub admin: bool,
}

impl SessionCaller {
    pub fn access(&self) -> SessionAccess {
        SessionAccess::for_user(self.multi_user, self.admin, self.username.clone())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionGrant {
    ReadWrite,
    ReadOnly,
    Revoked,
}

pub struct SessionRequest {
    original: SessionRead,
    caller: SessionCaller,
    grant: SessionGrant,
}

impl LiveSessions {
    /// The private front can renew a wait on a separate HTTP request. A
    /// recording may survive a transfer, so compare a registry-issued serial
    /// as well. Keep at most one serial per row and never recycle a value.
    pub fn wait_registration(&mut self, request: &SessionRequest) -> Option<NonZeroU32> {
        let read = request.read()?;
        let id = read.current(self).then(|| read.id())?;
        if let Some((original, serial)) = &self.indices.get(id)?.wait_registration
            && self.registration_current(original)
        {
            return Some(*serial);
        }
        let original = self.registration(id.to_vec())?;
        let serial = NonZeroU32::new(self.wait_sequence.checked_add(1)?)?;
        self.wait_sequence = serial.get();
        self.indices.get_mut(id)?.wait_registration = Some((original, serial));
        Some(serial)
    }

    pub fn select_request(&self, id: Id, caller: SessionCaller) -> Option<SessionRequest> {
        let original = self.read_session(id, &caller.access())?;
        let grant = if self.cleanup_pending(original.id()) {
            SessionGrant::ReadOnly
        } else {
            SessionGrant::ReadWrite
        };
        Some(SessionRequest {
            original,
            caller,
            grant,
        })
    }
}

impl SessionRequest {
    pub fn slot(&self) -> u32 {
        self.original.slot()
    }

    pub fn read(&self) -> Option<&SessionRead> {
        (self.grant != SessionGrant::Revoked).then_some(&self.original)
    }

    /// Check the registration after all caller and projection observations.
    /// Changing between two independently authorized principals still ends
    /// this selection. A fresh request must acquire its own grant.
    pub fn review(
        &mut self,
        live: &LiveSessions,
        caller: &SessionCaller,
        id: &[u16],
        owner: Option<&[u16]>,
    ) -> SessionGrant {
        if &self.caller != caller
            || self.original.id() != id
            || !self.original.current(live)
            || !live.owner_matches(id, owner)
        {
            self.grant = SessionGrant::Revoked;
        }
        self.grant
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_sessions::test_session;
    use std::rc::Rc;

    fn user() -> SessionCaller {
        SessionCaller {
            username: vec![7],
            multi_user: true,
            admin: false,
        }
    }

    fn live() -> LiveSessions {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        session.set_owner(Some(vec![7]));
        live.register(session, false).unwrap();
        live
    }

    fn review(request: &mut SessionRequest, live: &LiveSessions) -> SessionGrant {
        request.review(live, &user(), &[1], Some(&[7]))
    }

    #[test]
    fn repeated_waits_share_one_serial_only_while_the_registration_is_current() {
        let mut registry = live();
        let session = Rc::clone(&registry.indices[&[1][..]].session);
        let first = registry.select_request(vec![1], user()).unwrap();
        let serial = registry.wait_registration(&first).unwrap();
        let second = registry.select_request(vec![1], user()).unwrap();
        assert_eq!(registry.wait_registration(&second), Some(serial));
        assert!(live().wait_registration(&first).is_none());
        session.set_owner(Some(vec![8]));
        session.set_owner(Some(vec![7]));
        assert!(registry.wait_registration(&first).is_none());
        let next = registry.select_request(vec![1], user()).unwrap();
        let changed = registry.wait_registration(&next).unwrap();
        assert_ne!(serial, changed);
        registry.clear();
        registry.register(session, false).unwrap();
        let last = registry.select_request(vec![1], user()).unwrap();
        assert_ne!(registry.wait_registration(&last).unwrap(), changed);
        let cleanup = registry.claim_cleanup(vec![1], false).unwrap();
        assert!(registry.wait_registration(&last).is_none());
        assert!(registry.release_cleanup(&cleanup));
        registry.wait_sequence = u32::MAX;
        let fresh = registry.select_request(vec![1], user()).unwrap();
        assert!(registry.wait_registration(&fresh).is_none());
    }

    #[test]
    fn closing_views_can_never_acquire_write_access() {
        let mut live = live();
        let mut early = live.select_request(vec![1], user()).unwrap();
        assert_eq!(review(&mut early, &live), SessionGrant::ReadWrite);
        let cleanup = live.claim_cleanup(vec![1], false).unwrap();
        let mut closing = live.select_request(vec![1], user()).unwrap();
        assert_eq!(review(&mut closing, &live), SessionGrant::ReadOnly);
        assert!(live.release_cleanup(&cleanup));
        assert_eq!(review(&mut early, &live), SessionGrant::Revoked);
        assert_eq!(review(&mut closing, &live), SessionGrant::ReadOnly);
        let mut fresh = live.select_request(vec![1], user()).unwrap();
        assert_eq!(review(&mut fresh, &live), SessionGrant::ReadWrite);
    }

    #[test]
    fn changing_caller_or_access_mode_permanently_revokes_a_view() {
        let live = live();
        let mut admin = user();
        admin.admin = true;
        let mut single = user();
        single.multi_user = false;
        let mut other = user();
        other.username = vec![8];
        assert!(live.select_request(vec![1], other).is_none());
        for changed in [admin, single] {
            let mut request = live.select_request(vec![1], user()).unwrap();
            assert_eq!(
                request.review(&live, &changed, &[1], Some(&[7])),
                SessionGrant::Revoked
            );
            assert!(request.read().is_none());
            assert_eq!(review(&mut request, &live), SessionGrant::Revoked);
        }
    }

    #[test]
    fn mismatched_projections_and_foreign_registries_end_the_selection() {
        let registry = live();
        for (id, owner) in [(1, None), (1, Some(8)), (2, Some(7))] {
            let mut request = registry.select_request(vec![1], user()).unwrap();
            let owner = owner.map(|name| vec![name]);
            assert_eq!(
                request.review(&registry, &user(), &[id], owner.as_deref()),
                SessionGrant::Revoked
            );
            assert_eq!(review(&mut request, &registry), SessionGrant::Revoked);
        }
        let mut request = registry.select_request(vec![1], user()).unwrap();
        assert_eq!(review(&mut request, &live()), SessionGrant::Revoked);
    }

    #[test]
    fn reusing_the_slot_or_restoring_the_original_identity_cannot_reopen_access() {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        session.set_owner(Some(vec![7]));
        let slot = live.register(Rc::clone(&session), false).unwrap();
        let mut read = live.select_request(vec![1], user()).unwrap();
        assert_eq!(read.slot(), slot);
        session.set_owner(Some(vec![8]));
        session.set_owner(Some(vec![7]));
        assert_eq!(review(&mut read, &live), SessionGrant::Revoked);
        let mut next = live.select_request(vec![1], user()).unwrap();
        let replacement = test_session(vec![1]);
        replacement.set_owner(Some(vec![7]));
        assert_eq!(live.register(replacement, true), Some(slot));
        assert_eq!(live.register(session, true), Some(slot));
        assert_eq!(review(&mut next, &live), SessionGrant::Revoked);
    }
}
