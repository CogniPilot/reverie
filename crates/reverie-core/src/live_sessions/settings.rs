//! Select the live tab once. Reads, closing sessions and stopped pins have
//! different authority, even if their public session ids are identical.
use super::{Id, LiveSessions, Revision, SessionAccess, SessionIdentity};
use crate::{
    chat_message::trim,
    session_tab::SessionTab,
    session_terminal::{
        conversation::Conversation,
        runtime::{Runtime, RuntimeGeneration},
    },
};
use std::sync::{Arc, Weak};

pub enum SessionSettingTarget {
    Live(SessionEdit),
    Stopped(StoppedPin),
    Unavailable,
}

pub struct StoppedPin {
    id: Id,
    origin: Weak<()>,
    access: SessionAccess,
}

impl StoppedPin {
    pub fn allows(&self, live: &LiveSessions, owner: Option<&[u16]>) -> bool {
        self.origin.ptr_eq(&Arc::downgrade(&live.origin))
            && !live.protects_saved_record(&self.id)
            && self.access.allows(owner)
    }
}

/// The registration can guard several effects of a single settings request.
#[derive(Clone)]
pub struct SessionEdit {
    slot: u32,
    registration: Weak<()>,
    owner: Revision,
}

impl LiveSessions {
    pub fn select_setting(&self, id: Id, access: SessionAccess) -> SessionSettingTarget {
        if !self.protects_saved_record(&id) {
            return SessionSettingTarget::Stopped(StoppedPin {
                id,
                origin: Arc::downgrade(&self.origin),
                access,
            });
        }
        if self.cleanup_pending(&id) {
            return SessionSettingTarget::Unavailable;
        }
        let Some(row) = self.accessible(&id, &access) else {
            return SessionSettingTarget::Unavailable;
        };
        SessionSettingTarget::Live(SessionEdit {
            slot: row.slot,
            registration: Arc::downgrade(&row.proof),
            owner: row.session.owner_revision(),
        })
    }
}

impl SessionEdit {
    pub fn slot(&self) -> u32 {
        self.slot
    }

    pub fn current(&self) -> bool {
        self.registration.strong_count() != 0 && self.owner.current()
    }

    /// Capture the selected name before looking for a local transcript. No
    /// mutable session handles cross the background file operation boundary.
    pub fn into_title(
        self,
        session: &SessionIdentity,
        tab: &SessionTab,
        conversation: &Conversation,
        runtime: &Runtime,
    ) -> Option<SessionTitle> {
        let name = trim(tab.name());
        if name.is_empty()
            || tab.name_source() != "manual"
            || session.origin().remote
            || !self.owner.same(&session.owner_revision())
            || !self.current()
            || conversation.is_pending()
        {
            return None;
        }
        Some(SessionTitle {
            edit: self,
            name: name.to_vec(),
            title: tab.title_revision(),
            transcript: conversation.transcript_revision(),
            runtime: runtime.generation(),
        })
    }
}

pub struct SessionTitle {
    edit: SessionEdit,
    name: Id,
    title: Revision,
    transcript: Revision,
    runtime: RuntimeGeneration,
}

impl SessionTitle {
    pub fn current_name(&self) -> Option<&[u16]> {
        (self.edit.current()
            && self.title.current()
            && self.transcript.current()
            && self.runtime.current())
        .then_some(&self.name)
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

    fn select(live: &LiveSessions) -> SessionEdit {
        let SessionSettingTarget::Live(edit) = live.select_setting(vec![1], caller()) else {
            panic!("expected an editable live tab");
        };
        edit
    }

    #[test]
    fn stopped_pins_require_an_original_idle_registry_and_an_authorized_owner() {
        let mut live = LiveSessions::default();
        let SessionSettingTarget::Stopped(pin) = live.select_setting(vec![1], caller()) else {
            panic!("expected a stopped pin");
        };
        assert!(pin.allows(&live, Some(&[7])));
        assert!(!pin.allows(&live, None));
        assert!(!pin.allows(&live, Some(&[8])));
        assert!(!pin.allows(&LiveSessions::default(), Some(&[7])));
        let start = live.claim_vacancy(vec![1]).unwrap();
        assert!(!pin.allows(&live, Some(&[7])));
        assert!(matches!(
            live.select_setting(vec![1], caller()),
            SessionSettingTarget::Unavailable
        ));
        assert!(live.release_vacancy(&start));
        live.register(test_session(vec![1]), false).unwrap();
        assert!(!pin.allows(&live, Some(&[7])));
        assert!(matches!(
            live.select_setting(vec![1], caller()),
            SessionSettingTarget::Unavailable
        ));
    }

    #[test]
    fn held_reads_do_not_keep_edits_alive_through_cleanup_or_replacement() {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        session.set_owner(Some(vec![7]));
        let slot = live.register(Rc::clone(&session), false).unwrap();
        let read = live.read_session(vec![1], &caller()).unwrap();
        let edit = select(&live);
        assert_eq!(edit.slot(), slot);
        assert!(edit.current());
        let cleanup = live.claim_cleanup(vec![1], false).unwrap();
        assert!(matches!(
            live.select_setting(vec![1], caller()),
            SessionSettingTarget::Unavailable
        ));
        assert!(live.release_cleanup(&cleanup));
        assert!(!edit.current());
        assert!(!read.current(&live));
        let edit = select(&live);
        let held = live.capture_registration(vec![1]).unwrap();
        assert_eq!(live.register(session, true), Some(slot));
        assert!(!edit.current());
        assert!(!live.registration_current(&held));
        let edit = select(&live);
        live.remove(&[1]).unwrap();
        assert!(!edit.current());
    }

    #[test]
    fn a_runtime_switch_retires_the_title_even_when_the_same_mode_returns() {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        session.set_owner(Some(vec![7]));
        live.register(Rc::clone(&session), false).unwrap();
        let conversation = Conversation::restore(vec![2], vec![], false);
        let mut tab = SessionTab::new(vec![1], None);
        tab.rename(vec![65]);
        let mut runtime = Runtime::new(vec![1], false, None);
        let title = select(&live)
            .into_title(&session, &tab, &conversation, &runtime)
            .unwrap();
        runtime.select(vec![2], false);
        runtime.select(vec![1], false);
        assert!(title.current_name().is_none());
    }

    #[test]
    fn title_is_bound_to_one_live_owner_tab_and_conversation_even_after_round_trips() {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        session.set_owner(Some(vec![7]));
        live.register(Rc::clone(&session), false).unwrap();
        let mut conversation = Conversation::restore(vec![2], vec![], false);
        let mut tab = SessionTab::new(vec![1], None);
        let runtime = Runtime::new(vec![1], false, None);
        let title = |tab: &SessionTab, conversation: &Conversation| {
            select(&live).into_title(&session, tab, conversation, &runtime)
        };
        tab.rename(vec![32, 0xd800, 32]);
        assert!(
            select(&live)
                .into_title(&test_session(vec![1]), &tab, &conversation, &runtime)
                .is_none()
        );
        let first = title(&tab, &conversation).unwrap();
        assert!(!tab.rename_if_changed(tab.name().to_vec()));
        assert_eq!(first.current_name(), Some([0xd800].as_slice()));
        tab.rename(vec![9]);
        assert!(title(&tab, &conversation).is_none());
        tab.rename(vec![32, 0xd800, 32]);
        assert!(first.current_name().is_none());
        let second = title(&tab, &conversation).unwrap();
        conversation.begin_selection();
        assert!(title(&tab, &conversation).is_none());
        conversation.observe(vec![2], true);
        assert!(second.current_name().is_none());
        let third = title(&tab, &conversation).unwrap();
        session.set_owner(Some(vec![8]));
        session.set_owner(Some(vec![7]));
        assert!(third.current_name().is_none());
    }
}
