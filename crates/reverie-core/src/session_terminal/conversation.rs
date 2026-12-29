//! Provider transcript identity within a stable Office session.

use super::{SessionTerminal, context::ResetCause};
use crate::live_sessions::Revision;
use std::sync::Arc;

mod launch;
mod runtime;
pub use launch::{InteractiveLaunch, LaunchAliases, MuxLaunch, ResumeSource};
pub use runtime::{ForeignConversation, RuntimeScope, RuntimeSwitch, SavedThread};

const MAX_CHAIN: usize = 32;

#[derive(Clone)]
enum Selection {
    Unknown,
    Pending,
    Identified { id: Vec<u16>, first_hand: bool },
}

pub struct Conversation {
    origin: Arc<()>,
    transcript: Revision,
    selection: Selection,
    chain: Vec<Vec<u16>>,
    runtime_threads: runtime::RuntimeThreads,
}

// A rollback snapshot must not keep the previous transcript's edit authority.
impl Clone for Conversation {
    fn clone(&self) -> Self {
        Self {
            origin: Arc::clone(&self.origin),
            transcript: Revision::default(),
            selection: self.selection.clone(),
            chain: self.chain.clone(),
            runtime_threads: self.runtime_threads.clone(),
        }
    }
}

#[derive(Default)]
pub struct Change {
    pub id_changed: bool,
    pub tail_changed: bool,
    pub record_changed: bool,
}

impl Conversation {
    pub fn restore(launch_id: Vec<u16>, chain: Vec<Vec<u16>>, pending: bool) -> Self {
        let selection = if pending {
            Selection::Pending
        } else {
            let id = chain
                .last()
                .filter(|id| !id.is_empty())
                .cloned()
                .unwrap_or(launch_id);
            Selection::Identified {
                id,
                first_hand: false,
            }
        };
        Self {
            origin: Arc::new(()),
            transcript: Revision::default(),
            selection,
            chain,
            runtime_threads: runtime::RuntimeThreads::new(),
        }
    }

    pub fn id(&self) -> Option<&[u16]> {
        match &self.selection {
            Selection::Identified { id, .. } => Some(id),
            Selection::Unknown | Selection::Pending => None,
        }
    }

    pub fn is_pending(&self) -> bool {
        matches!(self.selection, Selection::Pending)
    }

    pub(crate) fn transcript_revision(&self) -> Revision {
        self.transcript.clone()
    }

    pub fn is_first_hand(&self) -> bool {
        matches!(
            self.selection,
            Selection::Identified {
                first_hand: true,
                ..
            }
        )
    }

    pub fn chain(&self) -> &[Vec<u16>] {
        &self.chain
    }

    pub fn begin_selection(&mut self) {
        self.transcript.replace();
        self.selection = Selection::Pending;
    }

    pub fn cancel_selection(&mut self) {
        if self.is_pending() {
            self.selection = Selection::Unknown;
        }
    }

    pub fn use_launch_alias(&mut self, id: Vec<u16>) {
        if !self.is_pending() && self.id() != Some(id.as_slice()) {
            self.transcript.replace();
            self.selection = Selection::Identified {
                id,
                first_hand: false,
            };
        }
    }

    /// A provider report or a launch awaiting runtime selection stays under
    /// the native conversation's existing proof rules.
    pub fn complete_interactive_launch(&mut self, launch: InteractiveLaunch) {
        if let Some(alias) =
            launch.alias(self.chain.last().map(Vec::as_slice), self.is_first_hand())
        {
            self.use_launch_alias(alias);
        }
    }

    pub fn launch_candidates(
        &self,
        session_id: Vec<u16>,
        explicit_resume: Option<Vec<u16>>,
    ) -> Vec<Vec<u16>> {
        launch::candidates(
            self.chain.last().map(Vec::as_slice),
            session_id,
            explicit_resume,
        )
    }

    /// An authenticated provider observation can settle a pending launch and
    /// update the history. A correlated transcript is only a current alias.
    pub fn observe(&mut self, id: Vec<u16>, first_hand: bool) -> Change {
        if id.is_empty() || (self.is_pending() && !first_hand) {
            return Change::default();
        }
        let id_changed = self.id() != Some(id.as_slice());
        if id_changed {
            self.transcript.replace();
        }
        let tail_changed = first_hand && self.chain.last() != Some(&id);
        if tail_changed {
            self.append(id.clone());
        }
        if id_changed || first_hand {
            self.selection = Selection::Identified { id, first_hand };
        }
        Change {
            id_changed,
            tail_changed,
            record_changed: id_changed || tail_changed,
        }
    }

    /// Settle the conversation and activity from the same admitted provider report.
    pub fn observe_provider_hook(
        &mut self,
        terminal: &mut SessionTerminal,
        id: Vec<u16>,
        prompt_submitted: bool,
        now: f64,
        monotonic: f64,
    ) -> Change {
        if id.is_empty() {
            return Change::default();
        }
        let change = self.observe(id, true);
        if prompt_submitted {
            terminal.record_submission(now, monotonic);
        }
        if change.tail_changed {
            terminal.note_context_reset(ResetCause::NewConversation, now);
        }
        change
    }

    /// A native recovery knows which conversation was running before the
    /// decision screen, even when that screen never produced a provider hook.
    pub fn observe_recovery(&mut self, id: Vec<u16>, previous: Option<Vec<u16>>) -> Change {
        let Some(previous) = previous.filter(|previous| {
            !id.is_empty()
                && !previous.is_empty()
                && previous != &id
                && !self.chain.contains(previous)
        }) else {
            return self.observe(id, true);
        };
        let tail_changed = self.chain.last() != Some(&id);
        self.append(previous);
        let mut change = self.observe(id, true);
        change.tail_changed = tail_changed;
        change.record_changed = true;
        change
    }

    fn append(&mut self, id: Vec<u16>) {
        if let Some(previous) = self.chain.iter().position(|value| *value == id) {
            self.chain.remove(previous);
        }
        self.chain.push(id);
        let trim = self.chain.len().saturating_sub(MAX_CHAIN);
        self.chain.drain(..trim);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_terminal::PanePlacement;

    #[test]
    fn provider_prompt_refreshes_submission_without_resetting_an_unchanged_conversation() {
        let mut conversation = Conversation::restore(vec![1], Vec::new(), true);
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        assert!(
            !conversation
                .observe_provider_hook(&mut terminal, Vec::new(), true, 100., 10.)
                .record_changed
        );
        assert_eq!(terminal.last_submit_at(), 0.);
        assert_eq!(terminal.context_reset().count, 0);
        assert!(conversation.is_pending());

        let first = conversation.observe_provider_hook(&mut terminal, vec![2], true, 200., 20.);
        assert!(first.id_changed && first.tail_changed && first.record_changed);
        assert!(conversation.is_first_hand());
        assert_eq!(terminal.last_submit_at(), 200.);
        assert_eq!(terminal.context_reset().conversation_at, 200.);

        let repeat = conversation.observe_provider_hook(&mut terminal, vec![2], true, 300., 30.);
        assert!(!repeat.record_changed);
        assert_eq!(terminal.last_submit_at(), 300.);
        assert_eq!(terminal.context_reset().count, 1);

        let successor =
            conversation.observe_provider_hook(&mut terminal, vec![3], false, 400., 40.);
        assert!(successor.record_changed);
        assert_eq!(terminal.last_submit_at(), 300.);
        assert_eq!(terminal.context_reset().count, 2);
        assert_eq!(terminal.context_reset().conversation_at, 400.);
        assert_eq!(conversation.chain(), [vec![2], vec![3]]);
    }

    #[test]
    fn pending_selection_accepts_only_a_provider_observation_and_retains_history() {
        let mut conversation = Conversation::restore(vec![1], vec![vec![2]], true);
        conversation.use_launch_alias(vec![1]);
        assert!(!conversation.observe(vec![3], false).record_changed);
        assert_eq!(conversation.id(), None);
        let observed = conversation.observe(vec![3], true);
        assert!(observed.id_changed && observed.tail_changed && observed.record_changed);
        assert!(conversation.is_first_hand());
        assert_eq!(conversation.chain(), [vec![2], vec![3]]);
    }

    #[test]
    fn interactive_launch_does_not_replace_a_pending_provider_selection() {
        let mut conversation = Conversation::restore(vec![1], vec![vec![2]], true);
        conversation.complete_interactive_launch(InteractiveLaunch {
            aliases: LaunchAliases {
                session_id: vec![1],
                explicit_resume: Some(vec![3]),
                omp_resume: None,
                codex_resume: None,
                configured_resume: None,
            },
            mux: None,
            resume_source: ResumeSource::Configured,
            remote: false,
        });
        assert!(conversation.is_pending());
        assert_eq!(conversation.id(), None);
        assert_eq!(conversation.chain(), [vec![2]]);
    }

    #[test]
    fn reporting_the_seed_earns_first_hand_proof_and_resume_moves_the_old_tail() {
        let mut conversation = Conversation::restore(vec![1], vec![vec![2], vec![3]], false);
        assert_eq!(conversation.id(), Some([3].as_slice()));
        assert!(!conversation.is_first_hand());
        assert!(!conversation.observe(vec![3], true).record_changed);
        assert!(conversation.is_first_hand());
        assert!(conversation.observe(vec![2], true).tail_changed);
        assert_eq!(conversation.chain(), [vec![3], vec![2]]);
        let change = conversation.observe(vec![4], false);
        assert!(change.id_changed);
        assert!(!change.tail_changed);
        assert!(!conversation.is_first_hand());
        assert_eq!(conversation.chain(), [vec![3], vec![2]]);
    }

    #[test]
    fn native_recovery_records_a_predecessor_missing_from_saved_history_once() {
        let mut conversation = Conversation::restore(vec![1], vec![vec![2], vec![4]], false);
        let change = conversation.observe_recovery(vec![4], Some(vec![3]));
        assert!(!change.id_changed && !change.tail_changed && change.record_changed);
        assert_eq!(conversation.chain(), [vec![2], vec![3], vec![4]]);
        assert!(conversation.is_first_hand());
        assert!(
            !conversation
                .observe_recovery(vec![4], Some(vec![3]))
                .record_changed
        );
    }

    #[test]
    fn a_saved_chain_survives_load_and_is_bounded_when_a_new_id_is_observed() {
        let chain: Vec<_> = (0..40).map(|id| vec![id]).collect();
        let mut conversation = Conversation::restore(vec![100], chain.clone(), false);
        assert_eq!(conversation.chain(), chain);
        assert!(conversation.observe(vec![41], true).tail_changed);
        assert_eq!(conversation.chain().len(), MAX_CHAIN);
        assert_eq!(conversation.chain().last(), Some(&vec![41]));
        assert_eq!(conversation.chain().first(), Some(&vec![9]));
    }
}
