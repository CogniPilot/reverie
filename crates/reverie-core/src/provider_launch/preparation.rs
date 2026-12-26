//! Order provider preparation before the original launch can dispatch.
use crate::live_sessions::effects::{Driver, Sequence, Turn};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreparationEffect {
    FullAccessDefault,
    ClaudeProfile,
    CodexWorkspaceTrust,
    WorkspaceSummaryHooks,
    CodexHookTrust,
    Complete,
}

pub(crate) struct ProviderPreparation {
    effects: Sequence<PreparationEffect>,
    completed: bool,
}

impl Default for ProviderPreparation {
    fn default() -> Self {
        use PreparationEffect::*;
        let effects: &[PreparationEffect] = &[
            FullAccessDefault,
            ClaudeProfile,
            CodexWorkspaceTrust,
            WorkspaceSummaryHooks,
            CodexHookTrust,
            Complete,
        ];
        Self {
            effects: Sequence::new(effects.into()),
            completed: false,
        }
    }
}

impl ProviderPreparation {
    pub(crate) fn reserve(&mut self) -> Option<Driver<PreparationEffect>> {
        self.effects.reserve_driver()
    }

    pub(crate) fn authorize(&mut self, turn: &Turn<PreparationEffect>, current: bool) -> bool {
        if !self.effects.authorize(turn, current) {
            return false;
        }
        self.completed = turn.effect() == PreparationEffect::Complete;
        true
    }

    pub(crate) fn completed(&self) -> bool {
        self.completed
    }
}
