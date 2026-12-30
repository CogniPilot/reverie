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
    Complete,
}

enum Phase {
    Applying(RuntimeAction),
    Retaining,
}

pub(super) struct RecipeChange {
    phase: Phase,
    effects: Sequence<RuntimeChangeEffect>,
    saved: Option<Turn<RuntimeChangeEffect>>,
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
            saved: None,
            launch: RecipeLaunch::default(),
        }
    }

    pub(super) fn launch(&self) -> RecipeLaunch {
        self.launch.clone()
    }

    pub(super) fn reserve_driver(&mut self) -> Option<Driver<RuntimeChangeEffect>> {
        self.effects.reserve_driver()
    }

    /// Once the dispatch callback has reported an unconfirmed outcome, retire
    /// the success path. Only the attempted recipe and its hold can be published.
    pub(super) fn retain_dispatch(&mut self) -> Option<Driver<RuntimeChangeEffect>> {
        use RuntimeChangeEffect::*;
        let Phase::Applying(action) = self.phase else {
            return None;
        };
        if self.launch.0.dispatch.get()?.reply() != Some(false) {
            return None;
        }
        self.phase = Phase::Retaining;
        self.effects = Sequence::new(match action {
            RuntimeAction::RecoverDead => [Persist, Complete].into(),
            RuntimeAction::StartDetached | RuntimeAction::RestartAttached => {
                [Persist, Project, Notify, Complete].into()
            }
        });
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
                && self.saved.as_ref().and_then(Turn::reply) == Some(true));
        if !self.effects.authorize(turn, current && ready && saved) {
            return false;
        }
        match turn.effect() {
            StartDetached | RestartAttached | RecoverDead => {
                return self.launch.0.dispatch.set(turn.clone()).is_ok();
            }
            SaveRuntime => self.saved = Some(turn.clone()),
            Project if publishing => self.launch.0.committed.store(true, Ordering::Release),
            _ => {}
        }
        true
    }
}
