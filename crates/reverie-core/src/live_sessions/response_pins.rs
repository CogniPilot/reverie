//! Each provider remembers at most one transcript choice per live assignment.
//! A worker completing after replacement can update only its detached pin.
use super::{LiveSessions, Revision, SessionRead};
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
    pub claude: ConversationPin,
    pub codex: ConversationPin,
}

impl LiveSessions {
    pub fn response_pins(&mut self, read: &SessionRead) -> Option<&ResponsePins> {
        if !read.current(self) {
            return None;
        }
        let row = self.indices.get_mut(read.id())?;
        if row
            .responses
            .as_ref()
            .is_none_or(|pins| !pins.assignment.current())
        {
            row.responses = Some(ResponsePins {
                assignment: row.session.owner_revision(),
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
    use crate::live_sessions::{SessionAccess, test_session};
    use std::rc::Rc;

    #[test]
    fn transcript_choices_belong_to_the_exact_registration_assignment_and_root() {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        live.register(Rc::clone(&session), false).unwrap();
        let caller = SessionAccess::for_user(false, false, vec![]);
        let root = Path::new("home-a");
        let read = live.read_session(vec![1], &caller).unwrap();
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
        let read = live.read_session(vec![1], &caller).unwrap();
        let pins = live.response_pins(&read).unwrap();
        assert!(pins.claude.known(root, 10.0).is_none());
        pins.codex.remember(root, 10.0, "second".into());
        pending.remember(root, 10.0, "late".into());
        assert_eq!(pins.codex.known(root, 10.0).as_deref(), Some("second"));
        live.register(session, true).unwrap();
        assert!(live.response_pins(&read).is_none());
        let next = live.read_session(vec![1], &caller).unwrap();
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
