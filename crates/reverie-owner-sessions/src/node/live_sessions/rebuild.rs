//! Drive the native rebuild while admitting each effect on the Office thread.
use super::{OfficeLiveSessions, OfficeRebuildEffect, OfficeSessionVacancy};
use crate::node::session_effects::drive;
use napi::{
    Error, Result, Status,
    bindgen_prelude::{ClassInstance, Promise},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::{
    live_sessions::effects::{Driver, Turn},
    reboot_plan::rebuild::{Effect, Settlement},
};

#[napi(string_enum = "kebab-case")]
pub enum OfficeRebuildSettlement {
    Restored,
    RetainHeld,
    Unconfirmed,
    Discard,
    Retry,
}

fn settlement(result: Option<Settlement>) -> Result<OfficeRebuildSettlement> {
    let action =
        result.ok_or_else(|| Error::from_reason("Rebuild settlement is no longer available"))?;
    Ok(match action {
        Settlement::Restored => OfficeRebuildSettlement::Restored,
        Settlement::RetainHeld => OfficeRebuildSettlement::RetainHeld,
        Settlement::Unconfirmed => OfficeRebuildSettlement::Unconfirmed,
        Settlement::Discard => OfficeRebuildSettlement::Discard,
        Settlement::Retry => OfficeRebuildSettlement::Retry,
    })
}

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
        self.0.vacancy_current(vacancy.0.vacancy()).then_some(())?;
        vacancy.0.reserve_driver().map(OfficeRebuildDriver)
    }

    #[napi]
    pub fn authorize_rebuild_turn(
        &self,
        mut vacancy: ClassInstance<'_, OfficeSessionVacancy>,
        turn: &OfficeRebuildTurn,
        owner_current: bool,
        offer_current: bool,
    ) -> bool {
        vacancy
            .0
            .authorize(&turn.0, &self.0, owner_current, offer_current)
    }

    #[napi]
    pub fn settle_rebuild(
        &self,
        mut vacancy: ClassInstance<'_, OfficeSessionVacancy>,
        provider_held: bool,
        owner_current: Option<bool>,
    ) -> Result<OfficeRebuildSettlement> {
        settlement(vacancy.0.settle(&self.0, owner_current, provider_held))
    }

    #[napi]
    pub fn finish_rebuild_discard(
        &self,
        mut vacancy: ClassInstance<'_, OfficeSessionVacancy>,
        confirmed: bool,
    ) -> Result<OfficeRebuildSettlement> {
        settlement(vacancy.0.finish_discard(&self.0, confirmed))
    }
}
