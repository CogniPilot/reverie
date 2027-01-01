//! Join one Rust recovery sequence to its saved rows before requesting any Office effects.
use super::OfficeLiveSessions;
use crate::node::{
    main_state::{OfficeSavedPaneRestore, OfficeStateSessions},
    session_effects::drive,
};
use napi::{
    Result, Status,
    bindgen_prelude::{ClassInstance, Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::live_sessions::{
    effects::{Driver, Turn},
    pane_recovery::{Effect, Plan, RecoveredWorkspace, Recovery},
};
use std::sync::Arc;

#[napi(object)]
pub struct OfficeRecoveryPane {
    pub id: Utf16String,
    pub mux: String,
    pub nested_resume: bool,
}

#[napi]
pub struct OfficePaneRecovery {
    pub(super) batch: Recovery,
    rows: Vec<Result<Option<OfficeSavedPaneRestore>>>,
}

#[napi]
pub struct OfficePaneRecoveryDriver(Driver<Effect>);

#[napi]
pub struct OfficePaneRecoveryTurn(pub(super) Turn<Effect>);

#[napi]
pub struct OfficeRecoveryWorkspace(RecoveredWorkspace);

#[napi]
impl OfficeRecoveryWorkspace {
    #[napi(getter)]
    pub fn path(&self) -> Utf16String {
        self.0.path().to_vec().into()
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeRecoveryAction {
    Offer,
    Restore,
    Hooks,
    Statistics,
    Watch,
    Complete,
    Skip,
}

type RecoveryEffects = ThreadsafeFunction<
    OfficePaneRecoveryTurn,
    Promise<bool>,
    OfficePaneRecoveryTurn,
    Status,
    false,
>;

#[napi]
impl OfficePaneRecoveryDriver {
    #[napi]
    pub async fn run(&self, effect: RecoveryEffects) -> Result<bool> {
        let effect = &effect;
        drive(&self.0, |turn| async move {
            effect
                .call_async_catch(OfficePaneRecoveryTurn(turn))
                .await?
                .await
        })
        .await
    }
}

#[napi]
impl OfficePaneRecoveryTurn {
    #[napi(getter)]
    pub fn index(&self) -> Option<u32> {
        match self.0.effect() {
            Effect::Restore(index) => Some(index),
            _ => None,
        }
    }
}

impl OfficePaneRecovery {
    pub(super) fn selected(
        &self,
        turn: &OfficePaneRecoveryTurn,
    ) -> Option<&OfficeSavedPaneRestore> {
        self.batch.adoption(&turn.0)?;
        self.rows
            .get(turn.index()? as usize)?
            .as_ref()
            .ok()?
            .as_ref()
    }

    pub(super) fn saved_current(
        &self,
        turn: &OfficePaneRecoveryTurn,
        saved: &OfficeStateSessions,
    ) -> bool {
        self.selected(turn)
            .is_some_and(|plan| saved.pane_restore_current(&plan.0))
    }
}

#[napi]
impl OfficePaneRecovery {
    #[napi]
    pub fn reserve(&mut self) -> Option<OfficePaneRecoveryDriver> {
        self.batch.reserve_driver().map(OfficePaneRecoveryDriver)
    }
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn begin_pane_recovery(
        &mut self,
        saved: &OfficeStateSessions,
        survivors: Vec<Utf16String>,
        registered: Vec<OfficeRecoveryPane>,
    ) -> Option<OfficePaneRecovery> {
        let survivors = survivors
            .into_iter()
            .map(|id| id.to_vec())
            .collect::<Vec<_>>();
        let ids = registered
            .iter()
            .map(|pane| pane.id.to_vec())
            .collect::<Vec<_>>();
        let rows = registered
            .into_iter()
            .map(|pane| saved.plan_surviving_pane(pane.id, pane.mux, pane.nested_resume))
            .collect::<Vec<_>>();
        let batch = Recovery::begin(&mut self.0, &survivors, &ids, |index| match &rows[index] {
            Ok(Some(plan)) => Plan::Restore {
                saved: plan.0.saved().is_some_and(|wire| wire != "null"),
            },
            Ok(None) => Plan::Excluded,
            Err(_) => Plan::Disputed,
        })?;
        Some(OfficePaneRecovery { batch, rows })
    }

    #[napi]
    pub fn authorize_pane_recovery(
        &self,
        mut recovery: ClassInstance<'_, OfficePaneRecovery>,
        turn: &OfficePaneRecoveryTurn,
        original_panes: bool,
    ) -> Option<OfficeRecoveryAction> {
        if !recovery.batch.authorize(&turn.0, &self.0) {
            return None;
        }
        Some(match turn.0.effect() {
            Effect::Offer => OfficeRecoveryAction::Offer,
            Effect::Restore(_) => OfficeRecoveryAction::Restore,
            Effect::Hooks if !original_panes || !recovery.batch.recovered(&self.0) => {
                OfficeRecoveryAction::Skip
            }
            Effect::Hooks => OfficeRecoveryAction::Hooks,
            Effect::Statistics => OfficeRecoveryAction::Statistics,
            Effect::Watch => OfficeRecoveryAction::Watch,
            Effect::Complete => OfficeRecoveryAction::Complete,
        })
    }

    #[napi]
    pub fn recovery_hook_workspaces(
        &self,
        mut recovery: ClassInstance<'_, OfficePaneRecovery>,
        turn: &OfficePaneRecoveryTurn,
    ) -> Vec<OfficeRecoveryWorkspace> {
        recovery
            .batch
            .hook_workspaces(&turn.0, &self.0)
            .into_iter()
            .map(OfficeRecoveryWorkspace)
            .collect()
    }

    #[napi]
    pub fn recovery_workspace_current(
        &self,
        recovery: &OfficePaneRecovery,
        workspace: &OfficeRecoveryWorkspace,
    ) -> bool {
        workspace.0.current(&recovery.batch, &self.0)
    }

    #[napi]
    pub fn selected_pane_restore(
        &self,
        recovery: &OfficePaneRecovery,
        turn: &OfficePaneRecoveryTurn,
        saved: &OfficeStateSessions,
        pane_current: bool,
    ) -> Option<OfficeSavedPaneRestore> {
        if !self.pane_adoption_unregistered(recovery, turn, saved, pane_current) {
            return None;
        }
        Some(OfficeSavedPaneRestore(Arc::clone(
            &recovery.selected(turn)?.0,
        )))
    }

    #[napi]
    pub fn finish_pane_recovery(
        &mut self,
        mut recovery: ClassInstance<'_, OfficePaneRecovery>,
        registrations: u32,
        original_panes: bool,
    ) -> bool {
        recovery
            .batch
            .finish(&mut self.0, registrations as usize, original_panes)
    }
}
