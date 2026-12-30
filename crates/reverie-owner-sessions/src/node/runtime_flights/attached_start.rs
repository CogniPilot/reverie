//! Bind interactive and shell start effects to their original runtime claim.
use super::{OfficeRuntimeFlights, OfficeStartEvidence, start_status};
use crate::node::session_effects::drive;
use napi::{
    Result, Status,
    bindgen_prelude::{Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::{
    live_sessions::effects::{Driver, Turn},
    runtime_flights::attached_start::AttachedStartEffect,
};

#[napi(string_enum = "kebab-case")]
pub enum OfficeAttachedStartEffect {
    PrepareListeners,
    Launch,
    Record,
    Persist,
    Announce,
    Publish,
}

#[napi]
pub struct OfficeAttachedStartDriver(Driver<AttachedStartEffect>);

#[napi]
pub struct OfficeAttachedStartTurn(Turn<AttachedStartEffect>);

type StartEffects = ThreadsafeFunction<
    OfficeAttachedStartTurn,
    Promise<bool>,
    OfficeAttachedStartTurn,
    Status,
    false,
>;

#[napi]
impl OfficeAttachedStartDriver {
    #[napi]
    pub async fn run(&self, effect: StartEffects) -> Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect
                .call_async_catch(OfficeAttachedStartTurn(turn))
                .await?
                .await
        })
        .await
    }
}

#[napi]
impl OfficeAttachedStartTurn {
    #[napi(getter)]
    pub fn effect(&self) -> OfficeAttachedStartEffect {
        match self.0.effect() {
            AttachedStartEffect::PrepareListeners => OfficeAttachedStartEffect::PrepareListeners,
            AttachedStartEffect::Launch => OfficeAttachedStartEffect::Launch,
            AttachedStartEffect::Record => OfficeAttachedStartEffect::Record,
            AttachedStartEffect::Persist => OfficeAttachedStartEffect::Persist,
            AttachedStartEffect::Announce => OfficeAttachedStartEffect::Announce,
            AttachedStartEffect::Publish => OfficeAttachedStartEffect::Publish,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeStartOutcome {
    pub status: String,
    pub dispatched: bool,
}

#[napi]
impl OfficeRuntimeFlights {
    #[napi]
    pub fn reserve_start_driver(
        &mut self,
        id: Utf16String,
        generation: u32,
    ) -> Option<OfficeAttachedStartDriver> {
        self.0
            .reserve_start_driver(&id, generation)
            .map(OfficeAttachedStartDriver)
    }

    #[napi]
    pub fn authorize_start_turn(
        &mut self,
        id: Utf16String,
        generation: u32,
        turn: &OfficeAttachedStartTurn,
        evidence: OfficeStartEvidence,
    ) -> bool {
        self.0
            .authorize_start_turn(&id, generation, &turn.0, &evidence.into())
    }

    #[napi]
    pub fn start_outcome(
        &mut self,
        id: Utf16String,
        generation: u32,
    ) -> Option<OfficeStartOutcome> {
        let outcome = self.0.start_outcome(&id, generation)?;
        Some(OfficeStartOutcome {
            status: start_status(outcome.status),
            dispatched: outcome.dispatched,
        })
    }
}
