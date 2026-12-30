//! Run recipe changes against the original live runtime claim.
use super::OfficeRuntimeFlights;
use crate::node::session_effects::drive;
use napi::{
    Result, Status,
    bindgen_prelude::{Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::{
    live_sessions::effects::{Driver, Turn},
    runtime_flights::change::{
        RecipeLaunch, RecoveryEvidence, RollbackEvidence, RuntimeAction, RuntimeChangeEffect,
    },
};

#[napi(string_enum = "kebab-case")]
pub enum OfficeRuntimeAction {
    StartDetached,
    RestartAttached,
    RecoverDead,
}

impl From<OfficeRuntimeAction> for RuntimeAction {
    fn from(action: OfficeRuntimeAction) -> Self {
        match action {
            OfficeRuntimeAction::StartDetached => Self::StartDetached,
            OfficeRuntimeAction::RestartAttached => Self::RestartAttached,
            OfficeRuntimeAction::RecoverDead => Self::RecoverDead,
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficePaneRecoveryEvidence {
    pub original_pane: bool,
    pub running_tasks: bool,
    pub stop_pending: bool,
}

impl From<OfficePaneRecoveryEvidence> for RecoveryEvidence {
    fn from(value: OfficePaneRecoveryEvidence) -> Self {
        Self {
            original_pane: value.original_pane,
            running_tasks: value.running_tasks,
            stop_pending: value.stop_pending,
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeRecipeRollbackEvidence {
    pub published: bool,
    pub originally_stopped: bool,
    pub current: bool,
    pub preserve_recipe: bool,
}

#[napi]
pub struct OfficeRecipeClaim {
    generation: u32,
    launch: RecipeLaunch,
}

#[napi]
impl OfficeRecipeClaim {
    #[napi(getter)]
    pub fn generation(&self) -> u32 {
        self.generation
    }

    #[napi(getter)]
    pub fn launched(&self) -> bool {
        self.launch.issued()
    }

    #[napi(getter)]
    pub fn committed(&self) -> bool {
        self.launch.committed()
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeRecipeEffect {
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

#[napi]
pub struct OfficeRecipeDriver(Driver<RuntimeChangeEffect>);

#[napi]
pub struct OfficeRecipeTurn(Turn<RuntimeChangeEffect>);

type RecipeEffects =
    ThreadsafeFunction<OfficeRecipeTurn, Promise<bool>, OfficeRecipeTurn, Status, false>;

#[napi]
impl OfficeRecipeDriver {
    #[napi]
    pub async fn run(&self, effect: RecipeEffects) -> Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect.call_async_catch(OfficeRecipeTurn(turn)).await?.await
        })
        .await
    }
}

#[napi]
impl OfficeRecipeTurn {
    #[napi(getter)]
    pub fn effect(&self) -> OfficeRecipeEffect {
        match self.0.effect() {
            RuntimeChangeEffect::ClaimIntent => OfficeRecipeEffect::ClaimIntent,
            RuntimeChangeEffect::Configure => OfficeRecipeEffect::Configure,
            RuntimeChangeEffect::SetMuxMode => OfficeRecipeEffect::SetMuxMode,
            RuntimeChangeEffect::Pin => OfficeRecipeEffect::Pin,
            RuntimeChangeEffect::StartDetached => OfficeRecipeEffect::StartDetached,
            RuntimeChangeEffect::Register => OfficeRecipeEffect::Register,
            RuntimeChangeEffect::PrepareListeners => OfficeRecipeEffect::PrepareListeners,
            RuntimeChangeEffect::RestartAttached => OfficeRecipeEffect::RestartAttached,
            RuntimeChangeEffect::RecoverDead => OfficeRecipeEffect::RecoverDead,
            RuntimeChangeEffect::Persist => OfficeRecipeEffect::Persist,
            RuntimeChangeEffect::SaveRuntime => OfficeRecipeEffect::SaveRuntime,
            RuntimeChangeEffect::Project => OfficeRecipeEffect::Project,
            RuntimeChangeEffect::Notify => OfficeRecipeEffect::Notify,
            RuntimeChangeEffect::RestoreRecipe => OfficeRecipeEffect::RestoreRecipe,
            RuntimeChangeEffect::RestorePin => OfficeRecipeEffect::RestorePin,
            RuntimeChangeEffect::StopLaunch => OfficeRecipeEffect::StopLaunch,
            RuntimeChangeEffect::DiscardLaunch => OfficeRecipeEffect::DiscardLaunch,
            RuntimeChangeEffect::RestartOriginal => OfficeRecipeEffect::RestartOriginal,
            RuntimeChangeEffect::Complete => OfficeRecipeEffect::Complete,
        }
    }
}

#[napi]
impl OfficeRuntimeFlights {
    #[napi]
    pub fn claim_recipe(
        &mut self,
        id: Utf16String,
        action: OfficeRuntimeAction,
    ) -> Option<OfficeRecipeClaim> {
        let (generation, launch) = self.0.claim_recipe(id.to_vec(), action.into())?;
        Some(OfficeRecipeClaim { generation, launch })
    }

    #[napi]
    pub fn reserve_recipe_driver(
        &mut self,
        id: Utf16String,
        generation: u32,
    ) -> Option<OfficeRecipeDriver> {
        self.0
            .reserve_recipe_driver(&id, generation)
            .map(OfficeRecipeDriver)
    }

    #[napi]
    pub fn rollback_recipe(
        &mut self,
        id: Utf16String,
        generation: u32,
        evidence: OfficeRecipeRollbackEvidence,
    ) -> Option<OfficeRecipeDriver> {
        self.0
            .rollback_recipe(
                &id,
                generation,
                &RollbackEvidence {
                    published: evidence.published,
                    originally_stopped: evidence.originally_stopped,
                    current: evidence.current,
                    preserve_recipe: evidence.preserve_recipe,
                },
            )
            .map(OfficeRecipeDriver)
    }

    #[napi]
    pub fn retain_recipe_dispatch(
        &mut self,
        id: Utf16String,
        generation: u32,
    ) -> Option<OfficeRecipeDriver> {
        self.0
            .retain_recipe_dispatch(&id, generation)
            .map(OfficeRecipeDriver)
    }

    #[napi]
    pub fn authorize_recipe_turn(
        &mut self,
        id: Utf16String,
        generation: u32,
        turn: &OfficeRecipeTurn,
        current: bool,
        recovery: Option<OfficePaneRecoveryEvidence>,
    ) -> bool {
        self.0.authorize_recipe_turn(
            &id,
            generation,
            &turn.0,
            current,
            recovery.map(Into::into).as_ref(),
        )
    }
}
