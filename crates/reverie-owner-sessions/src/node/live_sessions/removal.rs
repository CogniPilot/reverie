//! Run the native removal plan with exact cleanup admission on the Office thread.
use super::{OfficeLiveSessions, OfficeRemovalEffect, OfficeSessionCleanup};
use crate::node::session_effects::drive;
use crate::node::subagent_sources::OfficeSubagentSources;
use napi::{Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction};
use napi_derive::napi;
use reverie_core::live_sessions::{
    RemovalEffect,
    effects::{Driver, Turn},
};

#[napi]
pub struct OfficeRemovalDriver(Driver<RemovalEffect>);

#[napi]
pub struct OfficeRemovalTurn(Turn<RemovalEffect>);

type InstalledEffects =
    ThreadsafeFunction<OfficeRemovalTurn, Promise<bool>, OfficeRemovalTurn, Status, false>;

#[napi]
impl OfficeRemovalDriver {
    #[napi]
    pub async fn run(&self, effect: InstalledEffects) -> Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect
                .call_async_catch(OfficeRemovalTurn(turn))
                .await?
                .await
        })
        .await
    }
}

#[napi]
impl OfficeRemovalTurn {
    #[napi(getter)]
    pub fn effect(&self) -> OfficeRemovalEffect {
        self.0.effect().into()
    }
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn reserve_cleanup_lifecycle(
        &mut self,
        cleanup: &OfficeSessionCleanup,
    ) -> Option<OfficeRemovalDriver> {
        self.0
            .reserve_cleanup_lifecycle(&cleanup.claim)
            .map(OfficeRemovalDriver)
    }

    #[napi]
    pub fn authorize_cleanup_turn(
        &mut self,
        cleanup: &OfficeSessionCleanup,
        turn: &OfficeRemovalTurn,
    ) -> bool {
        self.0.authorize_cleanup_turn(&cleanup.claim, &turn.0)
    }

    #[napi]
    pub fn reserve_partial_cleanup_driver(
        &mut self,
        cleanup: &OfficeSessionCleanup,
        saved: bool,
    ) -> Option<OfficeRemovalDriver> {
        self.0
            .reserve_partial_cleanup_driver(&cleanup.claim, saved)
            .map(OfficeRemovalDriver)
    }

    #[napi]
    pub fn reserve_removal_driver(
        &mut self,
        cleanup: &OfficeSessionCleanup,
    ) -> Option<OfficeRemovalDriver> {
        self.0
            .reserve_removal_driver(&cleanup.claim)
            .map(OfficeRemovalDriver)
    }

    #[napi]
    pub fn authorize_removal_turn(
        &mut self,
        cleanup: &OfficeSessionCleanup,
        turn: &OfficeRemovalTurn,
        roster: Option<&OfficeSubagentSources>,
    ) -> bool {
        self.0.authorize_removal_turn(
            &cleanup.claim,
            &turn.0,
            roster.map(OfficeSubagentSources::roster),
        )
    }
}
