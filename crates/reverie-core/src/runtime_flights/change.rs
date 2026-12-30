//! Order one runtime change or dead-pane recovery under its original claim.
use crate::live_sessions::effects::{Driver, Sequence, Turn};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeAction {
    StartDetached,
    RestartAttached,
    RecoverDead,
}

pub struct RecoveryEvidence {
    pub original_pane: bool,
    pub running_tasks: bool,
    pub stop_pending: bool,
}

impl RecoveryEvidence {
    fn ready(&self) -> bool {
        self.original_pane && !self.running_tasks && !self.stop_pending
    }
}

/// The saved company intent and the result of the original vacancy claim.
/// Only the held runtime operation can select a rollback transport.
pub struct RollbackEvidence {
    pub published: bool,
    pub originally_stopped: bool,
    pub current: bool,
    pub preserve_recipe: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeChangeEffect {
    ClaimIntent,
    Configure,
    SetMuxMode,
    Pin,
    StartDetached,
    Register,
    PrepareListeners,
    RestartAttached,
    RecoverDead,
    Persist,
    SaveRuntime,
    Project,
    Notify,
    RestoreRecipe,
    RestorePin,
    StopLaunch,
    DiscardLaunch,
    RestartOriginal,
    Complete,
}

enum Phase {
    Applying(RuntimeAction),
    RollingBack,
    Retaining,
}

pub(super) struct RecipeChange {
    phase: Phase,
    effects: Sequence<RuntimeChangeEffect>,
    last: Option<Turn<RuntimeChangeEffect>>,
    launch: RecipeLaunch,
}

#[derive(Default)]
struct LaunchProgress {
    dispatch: OnceLock<Turn<RuntimeChangeEffect>>,
    committed: AtomicBool,
}

#[derive(Clone, Default)]
pub struct RecipeLaunch(Arc<LaunchProgress>);

impl RecipeLaunch {
    pub fn issued(&self) -> bool {
        self.0.dispatch.get().is_some()
    }

    /// The confirmed save and its original registration were checked before
    /// handing state to browser observers. Later failures cannot undo that save.
    pub fn committed(&self) -> bool {
        self.0.committed.load(Ordering::Acquire)
    }
}

impl RecipeChange {
    pub(super) fn new(action: RuntimeAction) -> Self {
        use RuntimeChangeEffect::*;
        let mut effects = vec![ClaimIntent];
        if action != RuntimeAction::RecoverDead {
            effects.extend([Configure, SetMuxMode, Pin]);
        }
        match action {
            RuntimeAction::StartDetached => {
                effects.extend([StartDetached, Register, PrepareListeners])
            }
            RuntimeAction::RestartAttached => effects.push(RestartAttached),
            RuntimeAction::RecoverDead => effects.push(RecoverDead),
        }
        // Saving and computing the browser view can each replace the registration.
        effects.extend([Persist, SaveRuntime, Project, Notify, Complete]);
        Self {
            phase: Phase::Applying(action),
            effects: Sequence::new(effects.into()),
            last: None,
            launch: RecipeLaunch::default(),
        }
    }

    pub(super) fn launch(&self) -> RecipeLaunch {
        self.launch.clone()
    }

    pub(super) fn reserve_driver(&mut self) -> Option<Driver<RuntimeChangeEffect>> {
        self.effects.reserve_driver()
    }

    /// A rollback consumes a failed application. Unanswered callbacks, a saved
    /// launch and the dead-pane recovery path never grant a second launch.
    pub(super) fn rollback(
        &mut self,
        evidence: &RollbackEvidence,
    ) -> Option<Driver<RuntimeChangeEffect>> {
        use RuntimeChangeEffect::*;
        let Phase::Applying(action) = self.phase else {
            return None;
        };
        let last = self.last.as_ref()?;
        let completed = last.reply()?;
        if self.launch.committed()
            || last.effect() == ClaimIntent
            || (last.effect() == Configure && !completed)
            || (completed && self.effects.next().is_some())
            || action == RuntimeAction::RecoverDead
        {
            return None;
        }
        let mut effects = vec![RestoreRecipe, RestorePin, SetMuxMode];
        if self.launch.issued() {
            effects.extend(evidence.transport(action));
        }
        // Discard persists the original snapshot and consumes the registration.
        if effects.last() != Some(&DiscardLaunch) {
            effects.extend([Persist, Complete]);
        }
        self.phase = Phase::RollingBack;
        self.replace_driver(effects.into())
    }

    /// Once the dispatch callback has reported an unconfirmed outcome, retire
    /// the success path. Only the attempted recipe and its hold can be published.
    pub(super) fn retain_dispatch(&mut self) -> Option<Driver<RuntimeChangeEffect>> {
        use RuntimeChangeEffect::*;
        let last = self.last.as_ref()?;
        if last.reply() != Some(false) {
            return None;
        }
        let effects = match (&self.phase, last.effect()) {
            (Phase::Applying(_), RecoverDead) | (Phase::RollingBack, RestartOriginal) => {
                [Persist, Complete].into()
            }
            (Phase::Applying(_), StartDetached | RestartAttached) => {
                [Persist, Project, Notify, Complete].into()
            }
            _ => return None,
        };
        self.phase = Phase::Retaining;
        self.replace_driver(effects)
    }

    fn replace_driver(
        &mut self,
        effects: Arc<[RuntimeChangeEffect]>,
    ) -> Option<Driver<RuntimeChangeEffect>> {
        self.last = None;
        self.effects = Sequence::new(effects);
        self.effects.reserve_driver()
    }

    pub(super) fn authorize(
        &mut self,
        turn: &Turn<RuntimeChangeEffect>,
        current: bool,
        recovery: Option<&RecoveryEvidence>,
    ) -> bool {
        use RuntimeChangeEffect::*;
        // The original dead pane must still be selected at dispatch. A successful
        // respawn legitimately replaces its process, so later effects use the claim.
        let ready = !matches!(self.phase, Phase::Applying(RuntimeAction::RecoverDead))
            || self.launch.issued()
            || recovery.is_some_and(RecoveryEvidence::ready);
        let publishing = turn.effect() == Project && matches!(self.phase, Phase::Applying(_));
        let saved = !publishing
            || (self.launch.0.dispatch.get().and_then(Turn::reply) == Some(true)
                && self.last.as_ref().is_some_and(|last| {
                    last.effect() == SaveRuntime && last.reply() == Some(true)
                }));
        let settled = !matches!(self.phase, Phase::RollingBack)
            || self
                .last
                .as_ref()
                .is_none_or(|last| last.reply() == Some(true));
        if !self
            .effects
            .authorize(turn, current && ready && saved && settled)
        {
            return false;
        }
        self.last = Some(turn.clone());
        match turn.effect() {
            StartDetached | RestartAttached | RecoverDead => {
                return self.launch.0.dispatch.set(turn.clone()).is_ok();
            }
            Project if publishing => self.launch.0.committed.store(true, Ordering::Release),
            _ => {}
        }
        true
    }
}

impl RollbackEvidence {
    fn transport(&self, action: RuntimeAction) -> Option<RuntimeChangeEffect> {
        use RuntimeChangeEffect::*;
        match action {
            RuntimeAction::StartDetached if self.published => Some(DiscardLaunch),
            RuntimeAction::StartDetached => Some(StopLaunch),
            RuntimeAction::RestartAttached if self.originally_stopped || !self.current => {
                Some(StopLaunch)
            }
            RuntimeAction::RestartAttached if !self.preserve_recipe => Some(RestartOriginal),
            RuntimeAction::RestartAttached | RuntimeAction::RecoverDead => None,
        }
    }
}

#[cfg(test)]
mod tests;
