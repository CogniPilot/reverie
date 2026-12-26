//! Run the exact effect turns admitted by a native session launch reservation.
use super::{OfficeLaunchClaim, OfficeLaunchFlights};
use crate::node::session_effects::drive;
use napi::{Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction};
use napi_derive::napi;
use reverie_core::{
    live_sessions::effects::{Driver, Turn},
    runtime_flights::launch::effects::LaunchEffect,
};

#[napi(string_enum = "kebab-case")]
pub enum OfficeLaunchEffect {
    ClaimIntent,
    RegisterSession,
    PrepareListeners,
    DeferLaunch,
    StartShell,
    StartInteractive,
    Publish,
}

#[napi]
pub struct OfficeLaunchDriver(Driver<LaunchEffect>);

#[napi]
pub struct OfficeLaunchTurn(Turn<LaunchEffect>);

type LaunchEffects =
    ThreadsafeFunction<OfficeLaunchTurn, Promise<bool>, OfficeLaunchTurn, Status, false>;

#[napi]
impl OfficeLaunchDriver {
    #[napi]
    pub async fn run(&self, effect: LaunchEffects) -> Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect.call_async_catch(OfficeLaunchTurn(turn)).await?.await
        })
        .await
    }
}

#[napi]
impl OfficeLaunchTurn {
    #[napi(getter)]
    pub fn effect(&self) -> OfficeLaunchEffect {
        match self.0.effect() {
            LaunchEffect::ClaimIntent => OfficeLaunchEffect::ClaimIntent,
            LaunchEffect::RegisterSession => OfficeLaunchEffect::RegisterSession,
            LaunchEffect::PrepareListeners => OfficeLaunchEffect::PrepareListeners,
            LaunchEffect::DeferLaunch => OfficeLaunchEffect::DeferLaunch,
            LaunchEffect::StartShell => OfficeLaunchEffect::StartShell,
            LaunchEffect::StartInteractive => OfficeLaunchEffect::StartInteractive,
            LaunchEffect::Publish => OfficeLaunchEffect::Publish,
        }
    }
}

#[napi]
impl OfficeLaunchFlights {
    #[napi]
    pub fn reserve_session_creation(
        &mut self,
        claim: &OfficeLaunchClaim,
        now: f64,
    ) -> Option<OfficeLaunchDriver> {
        self.0
            .reserve_session_creation(&claim.0, now)
            .map(OfficeLaunchDriver)
    }

    #[napi]
    pub fn reserve_quick_start(
        &mut self,
        claim: &OfficeLaunchClaim,
        deferred: bool,
        shell: bool,
        now: f64,
    ) -> Option<OfficeLaunchDriver> {
        self.0
            .reserve_quick_start(&claim.0, deferred, shell, now)
            .map(OfficeLaunchDriver)
    }

    #[napi]
    pub fn authorize_launch_turn(
        &mut self,
        claim: &OfficeLaunchClaim,
        turn: &OfficeLaunchTurn,
        current: bool,
        now: f64,
    ) -> bool {
        self.0
            .authorize_launch_turn(&claim.0, &turn.0, current, now)
    }
}
