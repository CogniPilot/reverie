//! Join the saved pane plan and the one native live-session vacancy.
use super::{OfficeLiveSessions, OfficeSessionSource};
use crate::node::main_state::{OfficeSavedPaneRestore, OfficeStateSessions};
use crate::node::session_effects::drive;
use napi::{
    Result, Status,
    bindgen_prelude::{ClassInstance, Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::live_sessions::{
    AdoptionEffect, PaneAdoption,
    effects::{Driver, Turn},
};
use reverie_store::main_state::SavedPaneRestore;
use std::sync::Arc;

#[napi]
pub struct OfficePaneAdoption {
    slot: PaneAdoption,
    saved: Arc<SavedPaneRestore>,
}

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
    pub fn select_pane_restores(
        &self,
        survivors: Vec<Utf16String>,
        registered: Vec<Utf16String>,
    ) -> Option<Vec<u32>> {
        let ids =
            |rows: Vec<Utf16String>| rows.into_iter().map(|id| id.to_vec()).collect::<Vec<_>>();
        PaneAdoption::select(&self.0, &ids(survivors), &ids(registered))
    }

    #[napi]
    pub fn claim_pane_adoption(
        &mut self,
        saved: &OfficeStateSessions,
        plan: &OfficeSavedPaneRestore,
    ) -> Option<OfficePaneAdoption> {
        if !saved.pane_restore_current(&plan.0) {
            return None;
        }
        let restore_saved = plan.0.saved().is_some_and(|wire| wire != "null");
        let slot = PaneAdoption::claim(&mut self.0, plan.0.id().to_vec(), restore_saved)?;
        Some(OfficePaneAdoption {
            slot,
            saved: Arc::clone(&plan.0),
        })
    }

    #[napi]
    pub fn pane_adoption_unregistered(
        &self,
        adoption: &OfficePaneAdoption,
        saved: &OfficeStateSessions,
        admitted: bool,
    ) -> bool {
        adoption.slot.unregistered(
            &self.0,
            admitted && saved.pane_restore_current(&adoption.saved),
        )
    }

    #[napi]
    pub fn pane_adoption_registered(
        &self,
        adoption: &OfficePaneAdoption,
        pane_current: bool,
    ) -> bool {
        adoption.slot.registered(&self.0, pane_current)
    }

    #[napi]
    pub fn reserve_pane_adoption(
        &self,
        mut adoption: ClassInstance<'_, OfficePaneAdoption>,
    ) -> Option<OfficePaneAdoptionDriver> {
        adoption.slot.reserve_driver().map(OfficePaneAdoptionDriver)
    }

    #[napi]
    pub fn authorize_pane_adoption_turn(
        &self,
        mut adoption: ClassInstance<'_, OfficePaneAdoption>,
        saved: &OfficeStateSessions,
        turn: &OfficePaneAdoptionTurn,
        pane_current: bool,
    ) -> bool {
        let admitted = saved.pane_restore_current(&adoption.saved);
        adoption
            .slot
            .authorize(&turn.0, &self.0, pane_current, admitted)
    }

    #[napi]
    pub fn publish_pane_adoption(
        &mut self,
        adoption: &OfficePaneAdoption,
        saved: &OfficeStateSessions,
        admitted: bool,
        source: &OfficeSessionSource,
    ) -> Option<u32> {
        adoption.slot.publish(
            &mut self.0,
            admitted && saved.pane_restore_current(&adoption.saved),
            source.shared(),
        )
    }

    #[napi]
    pub fn release_pane_adoption(&mut self, adoption: &OfficePaneAdoption) -> bool {
        adoption.slot.release(&mut self.0)
    }
}
