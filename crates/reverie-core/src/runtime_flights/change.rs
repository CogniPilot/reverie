//! Own the ordered effects of one runtime recipe change.
use crate::live_sessions::effects::{Driver, Sequence, Turn};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeChangeEffect {
    ClaimIntent,
    Configure,
    StartDetached,
    RestartAttached,
    Persist,
    Notify,
}

pub(super) struct RecipeChange {
    effects: Sequence<RuntimeChangeEffect>,
    launch: RecipeLaunch,
}

#[derive(Clone, Default)]
pub struct RecipeLaunch(Arc<AtomicBool>);

impl RecipeLaunch {
    pub fn issued(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl RecipeChange {
    pub(super) fn new(detached: bool) -> Self {
        use RuntimeChangeEffect::*;
        let start = if detached {
            StartDetached
        } else {
            RestartAttached
        };
        Self {
            effects: Sequence::new([ClaimIntent, Configure, start, Persist, Notify].into()),
            launch: RecipeLaunch::default(),
        }
    }

    pub(super) fn launch(&self) -> RecipeLaunch {
        self.launch.clone()
    }

    pub(super) fn reserve_driver(&mut self) -> Option<Driver<RuntimeChangeEffect>> {
        self.effects.reserve_driver()
    }

    pub(super) fn authorize(&mut self, turn: &Turn<RuntimeChangeEffect>, current: bool) -> bool {
        if !self.effects.authorize(turn, current) {
            return false;
        }
        if matches!(
            turn.effect(),
            RuntimeChangeEffect::StartDetached | RuntimeChangeEffect::RestartAttached
        ) {
            self.launch.0.store(true, Ordering::Release);
        }
        true
    }
}
