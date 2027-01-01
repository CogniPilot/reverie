//! Join the saved pane plan and the one native live-session vacancy.
use super::{OfficeLiveSessions, OfficePaneRecovery, OfficePaneRecoveryTurn, OfficeSessionSource};
use crate::node::main_state::OfficeStateSessions;
use crate::node::session_effects::drive;
use napi::{
    Result, Status,
    bindgen_prelude::{ClassInstance, Promise},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::live_sessions::{
    AdoptionEffect,
    effects::{Driver, Turn},
};

#[napi(string_enum = "kebab-case")]
pub enum OfficeAdoptionEffect {
    RestoreSaved,
    Publish,
    Listen,
    Attach,
    RecordRecovery,
    Complete,
}

impl From<AdoptionEffect> for OfficeAdoptionEffect {
    fn from(effect: AdoptionEffect) -> Self {
        match effect {
            AdoptionEffect::RestoreSaved => Self::RestoreSaved,
            AdoptionEffect::Publish => Self::Publish,
            AdoptionEffect::Listen => Self::Listen,
            AdoptionEffect::Attach => Self::Attach,
            AdoptionEffect::RecordRecovery => Self::RecordRecovery,
            AdoptionEffect::Complete => Self::Complete,
        }
    }
}

#[napi]
pub struct OfficePaneAdoptionDriver(Driver<AdoptionEffect>);

#[napi]
pub struct OfficePaneAdoptionTurn(Turn<AdoptionEffect>);

type InstalledEffects = ThreadsafeFunction<
    OfficePaneAdoptionTurn,
    Promise<bool>,
    OfficePaneAdoptionTurn,
    Status,
    false,
>;

#[napi]
impl OfficePaneAdoptionDriver {
    #[napi]
    pub async fn run(&self, effect: InstalledEffects) -> Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect
                .call_async_catch(OfficePaneAdoptionTurn(turn))
                .await?
                .await
        })
        .await
    }
}

#[napi]
impl OfficePaneAdoptionTurn {
    #[napi(getter)]
    pub fn effect(&self) -> OfficeAdoptionEffect {
        self.0.effect().into()
    }
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn pane_adoption_unregistered(
        &self,
        recovery: &OfficePaneRecovery,
        row: &OfficePaneRecoveryTurn,
        saved: &OfficeStateSessions,
        admitted: bool,
    ) -> bool {
        recovery.batch.adoption(&row.0).is_some_and(|slot| {
            slot.unregistered(&self.0, admitted && recovery.saved_current(row, saved))
        })
    }

    #[napi]
    pub fn pane_adoption_registered(
        &self,
        recovery: &OfficePaneRecovery,
        row: &OfficePaneRecoveryTurn,
        pane_current: bool,
    ) -> bool {
        recovery
            .batch
            .adoption(&row.0)
            .is_some_and(|slot| slot.registered(&self.0, pane_current))
    }

    #[napi]
    pub fn reserve_pane_adoption(
        &self,
        mut recovery: ClassInstance<'_, OfficePaneRecovery>,
        row: &OfficePaneRecoveryTurn,
    ) -> Option<OfficePaneAdoptionDriver> {
        recovery
            .batch
            .adoption_mut(&row.0)?
            .reserve_driver()
            .map(OfficePaneAdoptionDriver)
    }

    #[napi]
    pub fn authorize_pane_adoption_turn(
        &self,
        mut recovery: ClassInstance<'_, OfficePaneRecovery>,
        row: &OfficePaneRecoveryTurn,
        saved: &OfficeStateSessions,
        turn: &OfficePaneAdoptionTurn,
        pane_current: bool,
    ) -> bool {
        let admitted = recovery.saved_current(row, saved);
        recovery
            .batch
            .adoption_mut(&row.0)
            .is_some_and(|slot| slot.authorize(&turn.0, &self.0, pane_current, admitted))
    }

    #[napi]
    pub fn publish_pane_adoption(
        &mut self,
        recovery: &OfficePaneRecovery,
        row: &OfficePaneRecoveryTurn,
        saved: &OfficeStateSessions,
        admitted: bool,
        source: &OfficeSessionSource,
    ) -> Option<u32> {
        let selected = recovery.selected(row)?;
        let session = source.shared();
        let current = admitted
            && session.owned_by(selected.0.owner())
            && saved.pane_restore_current(&selected.0);
        recovery
            .batch
            .adoption(&row.0)?
            .publish(&mut self.0, current, session)
    }
}
