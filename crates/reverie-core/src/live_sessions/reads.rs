//! A read can observe a closing pane until its registration actually retires.
//! Keep these tickets distinct from the registrations that authorize effects.
use super::{Id, LiveSessions, SessionAccess, SessionRegistration};
use std::sync::Arc;

pub struct SessionRead {
    original: SessionRegistration,
    slot: u32,
}

impl SessionRead {
    pub fn id(&self) -> &[u16] {
        &self.original.id
    }

    pub fn slot(&self) -> u32 {
        self.slot
    }

    pub fn current(&self, live: &LiveSessions) -> bool {
        live.registration_current(&self.original)
    }
}

pub struct SessionListRead {
    origin: Arc<()>,
    rows: Vec<SessionRead>,
}

impl SessionListRead {
    pub fn slots(&self) -> impl Iterator<Item = u32> + '_ {
        self.rows.iter().map(SessionRead::slot)
    }

    /// Insertion order is stable for a registration. A same-slot replacement
    /// gets a new proof even if the ID and owner are unchanged.
    pub fn current(&self, live: &LiveSessions) -> bool {
        Arc::ptr_eq(&self.origin, &live.origin)
            && self.rows.len() == live.count()
            && self.rows.iter().all(|row| row.current(live))
    }

    /// A public observation must cover the exact selected rows, in order.
    pub fn matches<'a>(
        &self,
        live: &LiveSessions,
        observations: impl ExactSizeIterator<Item = (&'a [u16], Option<&'a [u16]>)>,
    ) -> bool {
        self.rows.len() == observations.len()
            && self.current(live)
            && self
                .rows
                .iter()
                .zip(observations)
                .all(|(row, (id, owner))| row.original.id == id && live.owner_matches(id, owner))
    }
}

impl LiveSessions {
    pub fn read_session(&self, id: Id, access: &SessionAccess) -> Option<SessionRead> {
        let row = self.accessible(&id, access)?;
        Some(SessionRead {
            slot: row.slot,
            original: self.registration(id)?,
        })
    }

    pub fn read_list(&self) -> Option<SessionListRead> {
        Some(SessionListRead {
            origin: Arc::clone(&self.origin),
            rows: self
                .entries
                .iter()
                .map(|(&slot, id)| {
                    Some(SessionRead {
                        slot,
                        original: self.registration(id.clone())?,
                    })
                })
                .collect::<Option<_>>()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_sessions::test_session;
    use std::rc::Rc;

    fn caller() -> SessionAccess {
        SessionAccess::for_user(true, false, vec![7])
    }

    #[test]
    fn ownership_is_exact_for_users_and_unrestricted_for_admin_or_single_user() {
        let name = [0xd83d, 0xde80];
        let user = SessionAccess::for_user(true, false, name.to_vec());
        let empty = SessionAccess::for_user(true, false, vec![]);
        let admin = SessionAccess::for_user(true, true, vec![]);
        let single = SessionAccess::for_user(false, false, vec![]);
        for owner in [None, Some(&[][..]), Some(&[0xd83d, 0xde81]), Some(&name)] {
            assert_eq!(user.allows(owner), owner == Some(&name[..]));
            assert!(!empty.allows(owner));
            assert!(admin.allows(owner));
            assert!(single.allows(owner));
        }
    }

    #[test]
    fn restricted_reads_are_private_and_do_not_grant_mutation_during_cleanup() {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        let slot = live.register(Rc::clone(&session), false).unwrap();
        assert!(live.read_session(vec![1], &caller()).is_none());
        session.set_owner(Some(vec![8]));
        assert!(live.read_session(vec![1], &caller()).is_none());
        session.set_owner(Some(vec![7]));
        let claim = live.claim_cleanup(vec![1], false).unwrap();
        let read = live.read_session(vec![1], &caller()).unwrap();
        assert_eq!(read.slot(), slot);
        assert!(live.capture_registration(vec![1]).is_none());
        assert!(read.current(&live));
        assert!(live.read_list().unwrap().current(&live));
        assert!(live.release_cleanup(&claim));
        live.remove(&[1]).unwrap();
        assert!(!read.current(&live));
    }

    #[test]
    fn a_same_slot_replacement_or_owner_round_trip_revokes_list_and_detail() {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        session.set_owner(Some(vec![7]));
        let slot = live.register(Rc::clone(&session), false).unwrap();
        let list = live.read_list().unwrap();
        let read = live.read_session(vec![1], &caller()).unwrap();
        session.set_owner(Some(vec![8]));
        session.set_owner(Some(vec![7]));
        assert!(!list.current(&live));
        assert!(!read.current(&live));
        let list = live.read_list().unwrap();
        let read = live.read_session(vec![1], &caller()).unwrap();
        let replacement = test_session(vec![1]);
        replacement.set_owner(Some(vec![7]));
        assert_eq!(live.register(replacement, true), Some(slot));
        assert!(!list.current(&live));
        assert!(!read.current(&live));
    }

    #[test]
    fn list_is_bound_to_the_original_registry_and_order() {
        let mut live = LiveSessions::default();
        let empty = live.read_list().unwrap();
        assert!(!empty.current(&LiveSessions::default()));
        let first = test_session(vec![8]);
        first.set_owner(Some(vec![7]));
        live.register(first, false).unwrap();
        assert!(!empty.current(&live));
        let partial = live.read_list().unwrap();
        live.register(test_session(vec![2]), false).unwrap();
        assert!(!partial.current(&live));
        let list = live.read_list().unwrap();
        let a = (&[8][..], Some(&[7][..]));
        let b = (&[2][..], None);
        assert!(list.matches(&live, [a, b].into_iter()));
        assert!(!list.matches(&live, [b, a].into_iter()));
        assert!(!list.matches(&live, [a, a].into_iter()));
        assert!(!list.matches(&live, [(a.0, None), b].into_iter()));
        assert!(!list.matches(&live, [a].into_iter()));
        live.clear();
        assert!(!list.current(&live));
    }
}
