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
    runtime_flights::change::{RecipeLaunch, RuntimeChangeEffect},
};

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
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeRecipeEffect {
    ClaimIntent,
    Configure,
    StartDetached,
    RestartAttached,
    Persist,
    Notify,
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
            RuntimeChangeEffect::StartDetached => OfficeRecipeEffect::StartDetached,
            RuntimeChangeEffect::RestartAttached => OfficeRecipeEffect::RestartAttached,
            RuntimeChangeEffect::Persist => OfficeRecipeEffect::Persist,
            RuntimeChangeEffect::Notify => OfficeRecipeEffect::Notify,
        }
    }
}

#[napi]
impl OfficeRuntimeFlights {
    #[napi]
    pub fn claim_recipe(&mut self, id: Utf16String, detached: bool) -> Option<OfficeRecipeClaim> {
        let (generation, launch) = self.0.claim_recipe(id.to_vec(), detached)?;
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
    pub fn authorize_recipe_turn(
        &mut self,
        id: Utf16String,
        generation: u32,
        turn: &OfficeRecipeTurn,
        current: bool,
    ) -> bool {
        self.0
            .authorize_recipe_turn(&id, generation, &turn.0, current)
    }
}
