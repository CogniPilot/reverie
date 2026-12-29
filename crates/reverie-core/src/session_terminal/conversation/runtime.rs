use super::{Conversation, Selection};
use indexmap::IndexMap;
use std::sync::Arc;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SavedThread {
    Id(Vec<u16>),
    /// Older on-disk data can be carried through without becoming a resume ID.
    LegacyJson(Vec<u16>),
}

pub(super) type RuntimeThreads = IndexMap<Vec<u16>, SavedThread>;

pub struct RuntimeScope(Vec<u16>);

impl RuntimeScope {
    pub fn new(mut mode: Vec<u16>, source: &[u16]) -> Self {
        mode.push(u16::from(b':'));
        mode.extend_from_slice(source);
        Self(mode)
    }
}

pub struct RuntimeSwitch {
    pub session_id: Vec<u16>,
    pub from: RuntimeScope,
    pub to: RuntimeScope,
    pub configured_thread: Option<Vec<u16>>,
    pub allow_observed_alias: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub struct ForeignConversation;

impl Conversation {
    pub fn with_runtime_threads(mut self, threads: Vec<(Vec<u16>, SavedThread)>) -> Self {
        self.runtime_threads = threads.into_iter().collect();
        self
    }

    pub fn runtime_threads(&self) -> impl Iterator<Item = (&[u16], &SavedThread)> {
        self.runtime_threads
            .iter()
            .map(|(scope, thread)| (scope.as_slice(), thread))
    }

    /// Use the pre-change observation because changing harnesses can retire a
    /// pending transcript selection before the account switch settles.
    pub fn switch_runtime(
        &mut self,
        before: &Self,
        change: RuntimeSwitch,
    ) -> Result<Option<Vec<u16>>, ForeignConversation> {
        if !self.same_session(before) {
            return Err(ForeignConversation);
        }
        if let Some(thread) = before.departing_thread(
            &change.session_id,
            change.configured_thread,
            change.allow_observed_alias,
        ) {
            self.runtime_threads
                .insert(change.from.0, SavedThread::Id(thread));
        }
        let target = match self.runtime_threads.get(&change.to.0) {
            Some(SavedThread::Id(thread)) if !thread.is_empty() => Some(thread.clone()),
            _ => None,
        };
        self.transcript.replace();
        self.selection = Selection::Identified {
            id: target.clone().unwrap_or(change.session_id),
            first_hand: false,
        };
        self.chain = target.iter().cloned().collect();
        Ok(target)
    }

    pub fn same_session(&self, before: &Self) -> bool {
        Arc::ptr_eq(&self.origin, &before.origin)
    }

    fn departing_thread(
        &self,
        session_id: &[u16],
        configured: Option<Vec<u16>>,
        allow_alias: bool,
    ) -> Option<Vec<u16>> {
        if self.is_pending() {
            return None;
        }
        configured.filter(|thread| !thread.is_empty()).or_else(|| {
            let id = self.id()?;
            (allow_alias && !id.is_empty() && id != session_id).then(|| id.to_vec())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    fn switch(from: &str, to: &str) -> RuntimeSwitch {
        RuntimeSwitch {
            session_id: text("launch"),
            from: RuntimeScope::new(text("codex"), &text(from)),
            to: RuntimeScope::new(text("codex"), &text(to)),
            configured_thread: None,
            allow_observed_alias: true,
        }
    }

    #[test]
    fn remembers_an_exact_account_thread_and_clears_current_observation_authority() {
        let launch = text("launch");
        let first = vec![0xd800, 91];
        let mut live = Conversation::restore(launch.clone(), Vec::new(), false);
        live.observe(first.clone(), true);
        assert_eq!(
            live.switch_runtime(&live.clone(), switch("subscription:a", "subscription:b")),
            Ok(None)
        );
        assert_eq!(live.id(), Some(launch.as_slice()));
        assert!(live.chain().is_empty());
        let previous = live.clone();
        assert_eq!(
            live.switch_runtime(&previous, switch("subscription:b", "subscription:a")),
            Ok(Some(first.clone()))
        );
        assert_eq!(live.chain(), [first]);
        assert!(!live.is_first_hand());
        assert_eq!(live.runtime_threads().count(), 1);
    }

    #[test]
    fn pending_departure_does_not_replace_the_last_known_thread() {
        let thread = text("last-good");
        let mut live = Conversation::restore(text("launch"), Vec::new(), true)
            .with_runtime_threads(vec![
                (
                    text("codex:subscription:a"),
                    SavedThread::Id(thread.clone()),
                ),
                (
                    text("codex:subscription:b"),
                    SavedThread::LegacyJson(text("123")),
                ),
            ]);
        let previous = live.clone();
        live.cancel_selection();
        let mut change = switch("subscription:a", "subscription:b");
        change.configured_thread = Some(text("unconfirmed-new"));
        assert_eq!(live.switch_runtime(&previous, change), Ok(None));
        assert_eq!(
            live.runtime_threads().last().unwrap().1,
            &SavedThread::LegacyJson(text("123"))
        );
        assert_eq!(
            live.switch_runtime(&live.clone(), switch("subscription:b", "subscription:a")),
            Ok(Some(thread))
        );
    }

    #[test]
    fn a_different_session_with_the_same_launch_id_cannot_supply_a_departure() {
        let mut live = Conversation::restore(text("launch"), Vec::new(), false);
        let foreign = Conversation::restore(text("launch"), vec![text("wrong")], false);
        assert_eq!(
            live.switch_runtime(&foreign, switch("subscription:a", "subscription:b")),
            Err(ForeignConversation)
        );
        assert_eq!(live.runtime_threads().count(), 0);
    }

    #[test]
    fn a_restored_provider_alias_is_remembered_but_an_unseen_account_uses_the_tab_id() {
        let mut live = Conversation::restore(text("provider-resume-id"), Vec::new(), false);
        assert_eq!(
            live.switch_runtime(&live.clone(), switch("subscription:a", "subscription:b")),
            Ok(None)
        );
        assert_eq!(live.id(), Some(text("launch").as_slice()));
        assert_eq!(
            live.switch_runtime(&live.clone(), switch("subscription:b", "subscription:a")),
            Ok(Some(text("provider-resume-id")))
        );
    }
}
