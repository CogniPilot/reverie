use super::Answer;
use indexmap::IndexMap;
use std::{cell::Cell, collections::HashMap, rc::Rc};

const ITEM_TTL_MS: f64 = 12.0 * 60.0 * 60.0 * 1000.0;

pub struct Prompt {
    owner: Rc<()>,
    session: Vec<u16>,
    id: Vec<u16>,
    created_at: f64,
    answer: Option<Cell<Answer>>,
}

impl Prompt {
    pub fn id(&self) -> &[u16] {
        &self.id
    }

    pub fn answer(&self) -> Option<Answer> {
        self.answer.as_ref().map(Cell::get)
    }

    pub fn expired(&self, now: f64) -> bool {
        now - self.created_at > ITEM_TTL_MS && self.answer() != Some(Answer::Unconfirmed)
    }
}

#[derive(Clone, Copy)]
pub enum Resolution {
    Answered,
    ResolvedInTerminal,
    Superseded,
    SessionEnded,
    Dismissed,
    Expired,
}

impl Resolution {
    fn releases_answer(self) -> bool {
        matches!(
            self,
            Self::Answered | Self::ResolvedInTerminal | Self::SessionEnded
        )
    }
}

struct Entry<T> {
    prompt: Rc<Prompt>,
    view: T,
}

/// One visible prompt and one possibly in-flight answer per session.
/// The transport supplies the projection to keep alive while either is held.
pub struct Inbox<T> {
    owner: Rc<()>,
    sequence: u64,
    stopped: bool,
    pending: IndexMap<Vec<u16>, Entry<T>>,
    answers: HashMap<Vec<u16>, Entry<T>>,
}

impl<T> Default for Inbox<T> {
    fn default() -> Self {
        Self {
            owner: Rc::new(()),
            sequence: 0,
            stopped: false,
            pending: IndexMap::new(),
            answers: HashMap::new(),
        }
    }
}

impl<T> Inbox<T> {
    pub fn create(&mut self, session: Vec<u16>, created_at: f64) -> Option<Rc<Prompt>> {
        if self.stopped || !created_at.is_finite() {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        let mut id = session.clone();
        id.push(u16::from(b':'));
        id.extend(self.sequence.to_string().encode_utf16());
        Some(Rc::new(Prompt {
            owner: Rc::clone(&self.owner),
            session,
            id,
            created_at,
            answer: Some(Cell::new(Answer::Pending)),
        }))
    }

    /// Keep a restored projection visible without reconstituting the original prompt's authority.
    pub fn unbound(&self, session: Vec<u16>, id: Vec<u16>, created_at: f64) -> Rc<Prompt> {
        Rc::new(Prompt {
            owner: Rc::clone(&self.owner),
            session,
            id,
            created_at,
            answer: None,
        })
    }

    pub fn current(&self, session: &[u16]) -> Option<&T> {
        self.pending.get(session).map(|entry| &entry.view)
    }

    pub fn answering(&self, session: &[u16]) -> Option<&T> {
        self.answers.get(session).map(|entry| &entry.view)
    }

    pub fn values(&self) -> Vec<&T> {
        let mut entries: Vec<_> = self.pending.values().collect();
        entries.sort_by(|a, b| a.prompt.created_at.total_cmp(&b.prompt.created_at));
        entries.into_iter().map(|entry| &entry.view).collect()
    }

    pub fn sessions(&self) -> impl Iterator<Item = &[u16]> {
        self.pending.keys().map(Vec::as_slice)
    }

    pub fn publish(&mut self, prompt: &Rc<Prompt>, view: T) -> Result<Option<T>, T> {
        if !self.open_for(prompt) {
            return Err(view);
        }
        Ok(self
            .pending
            .insert(prompt.session.clone(), entry(prompt, view))
            .map(|old| old.view))
    }

    pub fn restore(&mut self, prompt: &Rc<Prompt>, view: T) -> Result<(), T> {
        if self.pending.contains_key(prompt.session.as_slice()) {
            return Err(view);
        }
        self.publish(prompt, view).map(|_| ())
    }

    pub fn begin(&mut self, prompt: &Rc<Prompt>, view: T) -> Result<Option<T>, T> {
        if !self.open_for(prompt) || self.pending.contains_key(prompt.session.as_slice()) {
            return Err(view);
        }
        let Some(answer) = &prompt.answer else {
            return Err(view);
        };
        let mut state = answer.get();
        if !state.begin() {
            return Err(view);
        }
        answer.set(state);
        Ok(self
            .answers
            .insert(prompt.session.clone(), entry(prompt, view))
            .map(|old| old.view))
    }

    pub fn settle(&mut self, prompt: &Rc<Prompt>, confirmed: bool) -> (bool, Option<T>) {
        if !self.open_for(prompt) {
            return (false, None);
        }
        let Some(answer) = &prompt.answer else {
            return (false, None);
        };
        let mut state = answer.get();
        let settled = state.settle(confirmed);
        answer.set(state);
        let released = (settled && confirmed)
            .then(|| self.release_answer(prompt))
            .flatten();
        (settled, released)
    }

    pub fn remove(&mut self, prompt: &Rc<Prompt>, resolution: Resolution) -> [Option<T>; 2] {
        let session = prompt.session.as_slice();
        let pending = self.pending.get(session);
        if pending.is_some_and(|entry| !Rc::ptr_eq(&entry.prompt, prompt)) {
            return [None, None];
        }
        let visible = self.pending.shift_remove(session).map(|entry| entry.view);
        let answer = resolution
            .releases_answer()
            .then(|| self.release_answer(prompt))
            .flatten();
        [visible, answer]
    }

    pub fn stop(&mut self) -> impl Iterator<Item = T> {
        self.stopped = true;
        std::mem::take(&mut self.pending)
            .into_values()
            .chain(std::mem::take(&mut self.answers).into_values())
            .map(|entry| entry.view)
    }

    fn open_for(&self, prompt: &Prompt) -> bool {
        !self.stopped && Rc::ptr_eq(&self.owner, &prompt.owner)
    }

    fn release_answer(&mut self, prompt: &Rc<Prompt>) -> Option<T> {
        let session = prompt.session.as_slice();
        if !self
            .answers
            .get(session)
            .is_some_and(|entry| Rc::ptr_eq(&entry.prompt, prompt))
        {
            return None;
        }
        self.answers.remove(session).map(|entry| entry.view)
    }
}

fn entry<T>(prompt: &Rc<Prompt>, view: T) -> Entry<T> {
    Entry {
        prompt: Rc::clone(prompt),
        view,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str) -> Vec<u16> {
        id.encode_utf16().collect()
    }

    #[test]
    fn a_late_settlement_cannot_release_the_replacement() {
        let mut inbox = Inbox::default();
        let sid = session("session:one");
        let old = inbox.create(sid.clone(), 0.0).unwrap();
        let next = inbox.create(sid.clone(), 1.0).unwrap();
        assert_eq!(old.id(), session("session:one:1"));
        assert_eq!(inbox.begin(&old, "old"), Ok(None));
        assert_eq!(inbox.publish(&next, "new"), Ok(None));
        assert_eq!(inbox.restore(&old, "late"), Err("late"));
        assert_eq!(inbox.remove(&old, Resolution::SessionEnded), [None, None]);
        assert_eq!(inbox.settle(&old, true), (true, Some("old")));
        assert_eq!(inbox.current(&sid), Some(&"new"));
    }

    #[test]
    fn uncertainty_survives_dismissal_and_does_not_age_into_consent() {
        let mut inbox = Inbox::default();
        let sid = session("session");
        let prompt = inbox.create(sid.clone(), 0.0).unwrap();
        assert!(prompt.expired(ITEM_TTL_MS + 1.0));
        assert_eq!(inbox.begin(&prompt, "held"), Ok(None));
        assert_eq!(inbox.settle(&prompt, false), (true, None));
        assert_eq!(inbox.restore(&prompt, "visible"), Ok(()));
        assert!(!prompt.expired(ITEM_TTL_MS + 1.0));
        assert_eq!(
            inbox.remove(&prompt, Resolution::Dismissed),
            [Some("visible"), None]
        );
        assert_eq!(inbox.answering(&sid), Some(&"held"));
        assert_eq!(inbox.begin(&prompt, "replay"), Err("replay"));
    }

    #[test]
    fn shutdown_releases_both_indices_and_does_not_readmit_old_prompts() {
        let mut inbox = Inbox::default();
        let sid = session("session");
        let prompt = inbox.create(sid.clone(), 0.0).unwrap();
        assert_eq!(inbox.begin(&prompt, 1), Ok(None));
        assert_eq!(inbox.restore(&prompt, 2), Ok(()));
        assert_eq!(inbox.stop().collect::<Vec<_>>(), vec![2, 1]);
        assert_eq!(inbox.restore(&prompt, 3), Err(3));
        assert!(inbox.create(sid, 1.0).is_none());
    }

    #[test]
    fn a_copied_projection_can_return_without_its_answer_authority() {
        let mut inbox = Inbox::default();
        let sid = session("session");
        let original = inbox.create(sid.clone(), 0.0).unwrap();
        let unbound = inbox.unbound(sid.clone(), original.id().to_vec(), 0.0);
        assert_eq!(inbox.restore(&unbound, "copied"), Ok(()));
        assert_eq!(inbox.current(&sid), Some(&"copied"));
        assert_eq!(
            inbox.remove(&unbound, Resolution::Answered),
            [Some("copied"), None]
        );
        assert_eq!(inbox.begin(&unbound, "copied"), Err("copied"));
        assert!(unbound.expired(ITEM_TTL_MS + 1.0));
    }
}
