//! Await the Office effects chosen by the original provider launch or restart.
use super::session_effects::drive;
use napi::{Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction};
use napi_derive::napi;
use reverie_core::{
    live_sessions::effects::{Driver, Turn},
    provider_launch::preparation::PreparationEffect,
};

#[napi(string_enum = "kebab-case")]
pub enum OfficePreparationEffect {
    FullAccessDefault,
    ClaudeProfile,
    CodexWorkspaceTrust,
    WorkspaceSummaryHooks,
    CodexHookTrust,
    Complete,
}

#[napi]
pub struct OfficePreparationDriver(pub(super) Driver<PreparationEffect>);

#[napi]
pub struct OfficePreparationTurn(pub(super) Turn<PreparationEffect>);

type InstalledEffects =
    ThreadsafeFunction<OfficePreparationTurn, Promise<bool>, OfficePreparationTurn, Status, false>;

#[napi]
impl OfficePreparationDriver {
    #[napi]
    pub async fn run(&self, effect: InstalledEffects) -> Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect
                .call_async_catch(OfficePreparationTurn(turn))
                .await?
                .await
        })
        .await
    }
}

#[napi]
impl OfficePreparationTurn {
    #[napi(getter)]
    pub fn effect(&self) -> OfficePreparationEffect {
        match self.0.effect() {
            PreparationEffect::FullAccessDefault => OfficePreparationEffect::FullAccessDefault,
            PreparationEffect::ClaudeProfile => OfficePreparationEffect::ClaudeProfile,
            PreparationEffect::CodexWorkspaceTrust => OfficePreparationEffect::CodexWorkspaceTrust,
            PreparationEffect::WorkspaceSummaryHooks => {
                OfficePreparationEffect::WorkspaceSummaryHooks
            }
            PreparationEffect::CodexHookTrust => OfficePreparationEffect::CodexHookTrust,
            PreparationEffect::Complete => OfficePreparationEffect::Complete,
        }
    }
}
