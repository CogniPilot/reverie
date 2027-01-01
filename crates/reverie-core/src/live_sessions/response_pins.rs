//! Each provider remembers at most one transcript choice per live assignment.
//! A worker completing after replacement can update only its detached pin.
use super::terminal_scope::TerminalScope;
use super::{LiveSessions, Revision, SessionResponse};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

struct Choice {
    root: PathBuf,
    submitted: f64,
    conversation: String,
}

#[derive(Default, Clone)]
pub struct ConversationPin(Arc<Mutex<Option<Choice>>>);

impl ConversationPin {
    pub fn known(&self, root: &Path, submitted: f64) -> Option<String> {
        let choice = self.0.lock().ok()?;
        let current = choice.as_ref()?;
        (current.root == root && current.submitted == submitted)
            .then(|| current.conversation.clone())
    }

    pub fn remember(&self, root: &Path, submitted: f64, conversation: String) {
        if let Ok(mut choice) = self.0.lock() {
            *choice = Some(Choice {
                root: root.into(),
                submitted,
                conversation,
            });
        }
    }
}

pub struct ResponsePins {
    assignment: Revision,
    scope: TerminalScope,
    pub claude: ConversationPin,
    pub codex: ConversationPin,
}

impl LiveSessions {
    pub fn response_pins(&mut self, response: &SessionResponse) -> Option<&ResponsePins> {
        let (read, _) = response.original(self)?;
        let row = self.indices.get_mut(read.id())?;
        if row
            .responses
            .as_ref()
            .is_none_or(|pins| !pins.assignment.current() || !pins.scope.same(&response.scope))
        {
            row.responses = Some(ResponsePins {
                assignment: row.session.owner_revision(),
                scope: response.scope.clone(),
                claude: ConversationPin::default(),
                codex: ConversationPin::default(),
            });
        }
        row.responses.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        live_sessions::{ResponseObservation, SessionCaller, SessionSubject, test_session},
        session_terminal::{PanePlacement, SessionTerminal, runtime::Runtime},
    };
    use std::{cell::RefCell, rc::Rc};

    fn caller() -> SessionCaller {
        SessionCaller {
            username: vec![7],
            admin: false,
            multi_user: false,
        }
    }

    fn observation(submitted: f64) -> ResponseObservation {
        ResponseObservation {
            mode: vec![2],
            working_dir: None,
            submitted: Some(submitted),
            resume_id: None,
        }
    }

    fn select(live: &LiveSessions) -> SessionResponse {
        let mut read = live.select_response(vec![1], caller()).unwrap();
        assert!(read.original(live).is_none());
        assert!(read.review(live, &caller(), &[1], None, observation(10.0)));
        read
    }

    #[test]
    fn a_new_provider_or_restored_runtime_detaches_both_pending_pins() {
        for replace_provider in [true, false] {
            let mut live = LiveSessions::default();
            let session = test_session(vec![1]);
            let runtime = Rc::new(RefCell::new(Runtime::new(vec![2], false, None)));
            let pane = SessionTerminal::new(PanePlacement::Local, false, false, false);
            let (_subject, mut hooks) =
                SessionSubject::with_provider(Rc::clone(&session), Rc::clone(&runtime), &pane);
            live.register(session, false).unwrap();
            let mut old = select(&live);
            let root = Path::new("same-root");
            let original = live.response_pins(&old).unwrap();
            original.claude.remember(root, 10.0, "first".into());
            let late = original.codex.clone();
            if replace_provider {
                hooks.fence();
            } else {
                let saved = runtime.borrow().snapshot();
                runtime.borrow_mut().select(vec![3], false);
                assert!(runtime.borrow_mut().restore(&saved));
            }
            assert!(live.response_pins(&old).is_none());
            assert!(!old.review(&live, &caller(), &[1], None, observation(10.0)));
            let next = select(&live);
            let pins = live.response_pins(&next).unwrap();
            late.remember(root, 10.0, "late".into());
            assert!(pins.claude.known(root, 10.0).is_none());
            assert!(pins.codex.known(root, 10.0).is_none());
        }
    }

    #[test]
    fn a_changed_submission_or_caller_permanently_revokes_a_response() {
        let mut live = LiveSessions::default();
        live.register(test_session(vec![1]), false).unwrap();
        let mut read = select(&live);
        assert!(!read.review(&live, &caller(), &[1], None, observation(11.0)));
        assert!(!read.review(&live, &caller(), &[1], None, observation(10.0)));
        assert!(live.response_pins(&read).is_none());
        let mut read = select(&live);
        let other = SessionCaller {
            username: vec![9],
            ..caller()
        };
        assert!(!read.review(&live, &other, &[1], None, observation(10.0)));
        assert!(live.response_pins(&read).is_none());
    }

    #[test]
    fn binding_or_losing_a_terminal_cannot_restore_a_projection_read() {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        live.register(Rc::clone(&session), false).unwrap();
        let before = select(&live);
        let pane = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let runtime = Rc::new(RefCell::new(Runtime::new(vec![2], false, None)));
        let pair = SessionSubject::with_provider(session, runtime, &pane);
        assert!(live.response_pins(&before).is_none());
        let after = select(&live);
        drop(pair);
        assert!(live.response_pins(&after).is_none());
        assert!(live.select_response(vec![1], caller()).is_none());
    }

    #[test]
    fn transcript_choices_belong_to_the_exact_registration_assignment_and_root() {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        live.register(Rc::clone(&session), false).unwrap();
        let root = Path::new("home-a");
        let read = select(&live);
        let pins = live.response_pins(&read).unwrap();
        pins.claude.remember(root, 10.0, "first".into());
        assert_eq!(pins.claude.known(root, 10.0).as_deref(), Some("first"));
        assert!(pins.claude.known(root, 11.0).is_none());
        assert!(pins.claude.known(Path::new("home-b"), 10.0).is_none());
        assert!(pins.codex.known(root, 10.0).is_none());
        let pending = pins.codex.clone();
        session.set_owner(Some(vec![7]));
        session.set_owner(None);
        assert!(live.response_pins(&read).is_none());
        let read = select(&live);
        let pins = live.response_pins(&read).unwrap();
        assert!(pins.claude.known(root, 10.0).is_none());
        pins.codex.remember(root, 10.0, "second".into());
        pending.remember(root, 10.0, "late".into());
        assert_eq!(pins.codex.known(root, 10.0).as_deref(), Some("second"));
        live.register(session, true).unwrap();
        assert!(live.response_pins(&read).is_none());
        let next = select(&live);
        assert!(
            live.response_pins(&next)
                .unwrap()
                .codex
                .known(root, 10.0)
                .is_none()
        );
        assert!(LiveSessions::default().response_pins(&next).is_none());
    }
}
