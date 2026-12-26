//! Drive the native rebuild while admitting each effect on the Office thread.
use super::{OfficeLiveSessions, OfficeRebuildEffect, OfficeSessionVacancy};
use crate::node::session_effects::drive;
use napi::{
    Result, Status,
    bindgen_prelude::{ClassInstance, Promise},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::{
    live_sessions::effects::{Driver, Turn},
    reboot_plan::rebuild::Effect,
};

#[napi]
pub struct OfficeRebuildDriver(Driver<Effect>);

#[napi]
pub struct OfficeRebuildTurn(Turn<Effect>);

type InstalledEffects =
    ThreadsafeFunction<OfficeRebuildTurn, Promise<bool>, OfficeRebuildTurn, Status, false>;

#[napi]
impl OfficeRebuildDriver {
    #[napi]
    pub async fn run(&self, effect: InstalledEffects) -> Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect
                .call_async_catch(OfficeRebuildTurn(turn))
                .await?
                .await
        })
        .await
    }
}

#[napi]
impl OfficeRebuildTurn {
    #[napi(getter)]
    pub fn effect(&self) -> OfficeRebuildEffect {
        self.0.effect().into()
    }
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn reserve_rebuild(
        &self,
        mut vacancy: ClassInstance<'_, OfficeSessionVacancy>,
    ) -> Option<OfficeRebuildDriver> {
        self.0.vacancy_current(&vacancy.0).then_some(())?;
        vacancy.1.reserve_driver().map(OfficeRebuildDriver)
    }

    #[napi]
    pub fn authorize_rebuild_turn(
        &self,
        mut vacancy: ClassInstance<'_, OfficeSessionVacancy>,
        turn: &OfficeRebuildTurn,
        owner_current: bool,
        offer_current: bool,
    ) -> bool {
        let OfficeSessionVacancy(claim, rebuild) = &mut *vacancy;
        rebuild.authorize(&turn.0, &self.0, claim, owner_current, offer_current)
    }
}
