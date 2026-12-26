//! Restore a surviving pane through one original live-session vacancy.
use super::{
    LiveSessions, SessionIdentity, SessionVacancy,
    effects::{Driver, Sequence, Turn},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdoptionEffect {
    RestoreSaved,
    Publish,
    Listen,
    Attach,
    RecordRecovery,
    Complete,
}

const ADOPTION_EFFECTS: &[AdoptionEffect] = &[
    AdoptionEffect::RestoreSaved,
    AdoptionEffect::Publish,
    AdoptionEffect::Listen,
    AdoptionEffect::Attach,
    AdoptionEffect::RecordRecovery,
    AdoptionEffect::Complete,
];

pub struct PaneAdoption {
    vacancy: SessionVacancy,
    effects: Sequence<AdoptionEffect>,
}

impl PaneAdoption {
    pub fn claim(sessions: &mut LiveSessions, id: Vec<u16>, restore_saved: bool) -> Option<Self> {
        Some(Self {
            vacancy: sessions.claim_vacancy(id)?,
            effects: Sequence::new(ADOPTION_EFFECTS[usize::from(!restore_saved)..].into()),
        })
    }

    pub fn unregistered(&self, sessions: &LiveSessions, admitted: bool) -> bool {
        admitted
            && matches!(
                self.effects.next(),
                Some(
                    AdoptionEffect::RestoreSaved | AdoptionEffect::Publish | AdoptionEffect::Listen
                )
            )
            && sessions.vacancy_current(&self.vacancy)
    }

    pub fn registered(&self, sessions: &LiveSessions, pane_current: bool) -> bool {
        pane_current
            && matches!(
                self.effects.next(),
                Some(
                    AdoptionEffect::Listen
                        | AdoptionEffect::Attach
                        | AdoptionEffect::RecordRecovery
                        | AdoptionEffect::Complete
                )
            )
            && sessions.vacancy_published(&self.vacancy)
    }

    pub fn reserve_driver(&mut self) -> Option<Driver<AdoptionEffect>> {
        self.effects.reserve_driver()
    }

    pub fn authorize(
        &mut self,
        turn: &Turn<AdoptionEffect>,
        sessions: &LiveSessions,
        pane_current: bool,
        may_publish: bool,
    ) -> bool {
        let current = self.may_advance(sessions, pane_current, may_publish);
        self.effects.authorize(turn, current)
    }

    fn may_advance(&self, sessions: &LiveSessions, pane_current: bool, may_publish: bool) -> bool {
        match self.effects.next() {
            Some(AdoptionEffect::RestoreSaved | AdoptionEffect::Publish) => {
                self.unregistered(sessions, pane_current && may_publish)
            }
            Some(_) => self.registered(sessions, pane_current),
            None => false,
        }
    }

    pub fn publish(
        &self,
        sessions: &mut LiveSessions,
        admitted: bool,
        session: std::rc::Rc<SessionIdentity>,
    ) -> Option<u32> {
        if self.effects.next() != Some(AdoptionEffect::Listen)
            || !self.unregistered(sessions, admitted)
        {
            return None;
        }
        sessions.publish_vacancy(&self.vacancy, session)
    }

    pub fn release(&self, sessions: &mut LiveSessions) -> bool {
        sessions.release_vacancy(&self.vacancy)
    }

    #[cfg(test)]
    fn next_effect(
        &mut self,
        sessions: &LiveSessions,
        pane_current: bool,
        may_publish: bool,
    ) -> Option<AdoptionEffect> {
        let current = self.may_advance(sessions, pane_current, may_publish);
        self.effects.advance(current)
    }
}

#[cfg(test)]
mod tests {
    use super::{AdoptionEffect::*, *};
    use crate::live_sessions::test_session;

    #[test]
    fn applies_saved_history_before_adopting_and_observes_the_same_published_slot() {
        let mut sessions = LiveSessions::default();
        let adoption = &mut PaneAdoption::claim(&mut sessions, vec![1], true).unwrap();

        assert!(PaneAdoption::claim(&mut sessions, vec![1], true).is_none());
        assert!(
            adoption
                .publish(&mut sessions, true, test_session(vec![1]))
                .is_none()
        );
        assert_eq!(
            adoption.next_effect(&sessions, true, true),
            Some(RestoreSaved)
        );
        assert!(adoption.unregistered(&sessions, true));
        assert_eq!(adoption.next_effect(&sessions, true, true), Some(Publish));
        assert!(
            adoption
                .publish(&mut sessions, false, test_session(vec![1]))
                .is_none()
        );
        assert!(
            adoption
                .publish(&mut sessions, true, test_session(vec![1]))
                .is_some()
        );
        assert!(!adoption.unregistered(&sessions, true));
        for effect in [Listen, Attach, RecordRecovery, Complete] {
            assert_eq!(adoption.next_effect(&sessions, true, false), Some(effect));
        }
        assert_eq!(adoption.next_effect(&sessions, true, false), None);
    }

    #[test]
    fn changing_the_saved_plan_prevents_publication() {
        let mut sessions = LiveSessions::default();
        let adoption = &mut PaneAdoption::claim(&mut sessions, vec![1], true).unwrap();
        assert_eq!(
            adoption.next_effect(&sessions, true, true),
            Some(RestoreSaved)
        );
        assert_eq!(adoption.next_effect(&sessions, true, false), None);
        assert!(
            adoption
                .publish(&mut sessions, true, test_session(vec![1]))
                .is_none()
        );
        assert!(adoption.release(&mut sessions));
        assert!(sessions.claim_vacancy(vec![1]).is_some());
    }

    #[test]
    fn replacing_the_published_slot_refuses_attach_and_recovery() {
        let mut sessions = LiveSessions::default();
        let adoption = &mut PaneAdoption::claim(&mut sessions, vec![1], false).unwrap();
        assert_eq!(adoption.next_effect(&sessions, true, true), Some(Publish));
        let slot = adoption
            .publish(&mut sessions, true, test_session(vec![1]))
            .unwrap();
        assert_eq!(adoption.next_effect(&sessions, true, false), Some(Listen));
        assert_eq!(sessions.register(test_session(vec![1]), true), Some(slot));
        assert!(!adoption.registered(&sessions, true));
        assert_eq!(adoption.next_effect(&sessions, true, false), None);
        assert!(!adoption.release(&mut sessions));
        assert_eq!(sessions.get(&[1]), Some(slot));
    }

    #[test]
    fn a_dispatch_without_saved_settings_starts_at_publish_and_stops_if_the_pane_changes() {
        let mut sessions = LiveSessions::default();
        let mut adoption = PaneAdoption::claim(&mut sessions, vec![1], false).unwrap();
        let driver = adoption.reserve_driver().unwrap();
        let mut turns = driver.take_turns().unwrap();
        let publish = turns.next().unwrap();
        assert_eq!(publish.effect(), Publish);
        assert!(adoption.authorize(&publish, &sessions, true, true));
        assert!(
            adoption
                .publish(&mut sessions, true, test_session(vec![1]))
                .is_some()
        );

        let listen = turns.next().unwrap();
        assert!(adoption.authorize(&listen, &sessions, true, false));
        let attach = turns.next().unwrap();
        assert!(!adoption.authorize(&attach, &sessions, false, false));
        assert!(!adoption.authorize(&attach, &sessions, true, false));
        assert!(!attach.admitted());
    }
}
