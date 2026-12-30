//! Serialize attached and one-shot starts with runtime changes for the same session.
use super::{
    RuntimeFlights,
    change::{
        RecipeChange, RecipeLaunch, RecoveryEvidence, RollbackEvidence, RuntimeAction,
        RuntimeChangeEffect,
    },
    selection::{SelectionDriver, SelectionKind},
};
use crate::live_sessions::effects::{Driver, Sequence, Turn};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartStatus {
    Ready,
    Changed,
    Stopped,
    Forbidden,
    Busy,
}

pub struct StartEvidence {
    pub registered: bool,
    pub stopped: bool,
    pub authorized: bool,
    pub busy: bool,
}

impl StartEvidence {
    fn status(&self, pending: bool) -> StartStatus {
        if !self.registered {
            return StartStatus::Changed;
        }
        if self.stopped {
            return StartStatus::Stopped;
        }
        if !self.authorized {
            return StartStatus::Forbidden;
        }
        if pending && self.busy {
            return StartStatus::Busy;
        }
        StartStatus::Ready
    }
}

enum RuntimeOperation {
    Change,
    Recipe(RecipeChange),
    Selection { _registration: Arc<()> },
    Start(AttachedStart),
    Prompt(StartOutcome),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachedStartEffect {
    PrepareListeners,
    Launch,
    Record,
    Persist,
    Announce,
    Publish,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StartOutcome {
    pub status: StartStatus,
    pub dispatched: bool,
}

impl StartOutcome {
    const PENDING: Self = Self {
        status: StartStatus::Ready,
        dispatched: false,
    };

    fn observe(&mut self, evidence: &StartEvidence) -> StartStatus {
        if self.status == StartStatus::Ready {
            self.status = evidence.status(!self.dispatched);
        }
        self.status
    }
}

struct AttachedStart {
    effects: Sequence<AttachedStartEffect>,
    outcome: StartOutcome,
}

impl AttachedStart {
    fn new() -> Self {
        use AttachedStartEffect::*;
        Self {
            // Persistence and broadcasts can each change the original registration.
            effects: Sequence::new(
                [PrepareListeners, Launch, Record, Persist, Announce, Publish].into(),
            ),
            outcome: StartOutcome::PENDING,
        }
    }

    fn authorize(&mut self, turn: &Turn<AttachedStartEffect>, evidence: &StartEvidence) -> bool {
        if !self.effects.owns_next(turn) {
            return false;
        }
        let current = self.outcome.observe(evidence) == StartStatus::Ready;
        if !self.effects.authorize(turn, current) {
            return false;
        }
        if turn.effect() == AttachedStartEffect::Launch {
            self.outcome.dispatched = true;
        }
        true
    }
}

#[derive(Default)]
pub struct SessionRuntimeFlights(RuntimeFlights<RuntimeOperation>);

impl SessionRuntimeFlights {
    pub fn current(&self, id: &[u16]) -> Option<u32> {
        self.0.current(id)
    }

    pub fn claim_change(&mut self, id: Vec<u16>) -> Option<u32> {
        self.0.claim(id, RuntimeOperation::Change)
    }

    pub fn claim_selection(
        &mut self,
        id: Vec<u16>,
        kind: SelectionKind,
    ) -> Option<(u32, SelectionDriver)> {
        let registration = Arc::new(());
        let driver = SelectionDriver {
            registration: Arc::downgrade(&registration),
            kind,
            started: Default::default(),
        };
        let generation = self.0.claim(
            id,
            RuntimeOperation::Selection {
                _registration: registration,
            },
        )?;
        Some((generation, driver))
    }

    pub fn claim_recipe(
        &mut self,
        id: Vec<u16>,
        action: RuntimeAction,
    ) -> Option<(u32, RecipeLaunch)> {
        let recipe = RecipeChange::new(action);
        let launch = recipe.launch();
        self.0
            .claim(id, RuntimeOperation::Recipe(recipe))
            .map(|generation| (generation, launch))
    }

    pub fn reserve_recipe_driver(
        &mut self,
        id: &[u16],
        generation: u32,
    ) -> Option<Driver<RuntimeChangeEffect>> {
        self.recipe_mut(id, generation)?.reserve_driver()
    }

    pub fn rollback_recipe(
        &mut self,
        id: &[u16],
        generation: u32,
        evidence: &RollbackEvidence,
    ) -> Option<Driver<RuntimeChangeEffect>> {
        self.recipe_mut(id, generation)?.rollback(evidence)
    }

    pub fn retain_recipe_dispatch(
        &mut self,
        id: &[u16],
        generation: u32,
    ) -> Option<Driver<RuntimeChangeEffect>> {
        self.recipe_mut(id, generation)?.retain_dispatch()
    }

    pub fn authorize_recipe_turn(
        &mut self,
        id: &[u16],
        generation: u32,
        turn: &Turn<RuntimeChangeEffect>,
        current: bool,
        recovery: Option<&RecoveryEvidence>,
    ) -> bool {
        self.recipe_mut(id, generation)
            .is_some_and(|recipe| recipe.authorize(turn, current, recovery))
    }

    fn recipe_mut(&mut self, id: &[u16], generation: u32) -> Option<&mut RecipeChange> {
        match self.operation_mut(id, generation)? {
            RuntimeOperation::Recipe(recipe) => Some(recipe),
            _ => None,
        }
    }

    pub fn release(&mut self, id: &[u16], generation: u32) -> bool {
        self.0.release(id, generation)
    }

    pub fn claim_start(
        &mut self,
        id: Vec<u16>,
        evidence: &StartEvidence,
    ) -> Result<u32, StartStatus> {
        self.claim_launch(id, evidence, || {
            RuntimeOperation::Start(AttachedStart::new())
        })
    }

    pub fn claim_prompt(
        &mut self,
        id: Vec<u16>,
        evidence: &StartEvidence,
    ) -> Result<u32, StartStatus> {
        self.claim_launch(id, evidence, || {
            RuntimeOperation::Prompt(StartOutcome::PENDING)
        })
    }

    fn claim_launch(
        &mut self,
        id: Vec<u16>,
        evidence: &StartEvidence,
        operation: impl FnOnce() -> RuntimeOperation,
    ) -> Result<u32, StartStatus> {
        let status = evidence.status(true);
        if status != StartStatus::Ready {
            return Err(status);
        }
        self.0.claim(id, operation()).ok_or(StartStatus::Busy)
    }

    /// Consume the one prompt launch after preparing the durable intent. The
    /// provider still requires its own exact receipt at the physical effect.
    pub fn authorize_prompt(
        &mut self,
        id: &[u16],
        generation: u32,
        evidence: &StartEvidence,
    ) -> bool {
        let Some(RuntimeOperation::Prompt(prompt)) = self.operation_mut(id, generation) else {
            return false;
        };
        if prompt.dispatched || prompt.observe(evidence) != StartStatus::Ready {
            return false;
        }
        prompt.dispatched = true;
        true
    }

    pub fn reserve_start_driver(
        &mut self,
        id: &[u16],
        generation: u32,
    ) -> Option<Driver<AttachedStartEffect>> {
        self.start_mut(id, generation)?.effects.reserve_driver()
    }

    pub fn authorize_start_turn(
        &mut self,
        id: &[u16],
        generation: u32,
        turn: &Turn<AttachedStartEffect>,
        evidence: &StartEvidence,
    ) -> bool {
        self.start_mut(id, generation)
            .is_some_and(|start| start.authorize(turn, evidence))
    }

    pub fn observe_start(
        &mut self,
        id: &[u16],
        generation: u32,
        evidence: &StartEvidence,
    ) -> StartStatus {
        match self.operation_mut(id, generation) {
            Some(RuntimeOperation::Start(start)) => start.outcome.observe(evidence),
            Some(RuntimeOperation::Prompt(prompt)) => prompt.observe(evidence),
            _ => StartStatus::Changed,
        }
    }

    pub fn start_outcome(&mut self, id: &[u16], generation: u32) -> Option<StartOutcome> {
        Some(self.start_mut(id, generation)?.outcome)
    }

    fn operation_mut(&mut self, id: &[u16], generation: u32) -> Option<&mut RuntimeOperation> {
        if self.current(id) != Some(generation) {
            return None;
        }
        self.0.detail_mut(id)
    }

    fn start_mut(&mut self, id: &[u16], generation: u32) -> Option<&mut AttachedStart> {
        match self.operation_mut(id, generation)? {
            RuntimeOperation::Start(start) => Some(start),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
