//! Drive an in-place runtime selection while the registry owns its claim.
use super::OfficeRuntimeFlights;
use napi::{
    Result, Status,
    bindgen_prelude::{Promise, Utf16String},
    threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::runtime_flights::{
    owner_restart::{OwnerRestartEffect, OwnerRestartFeedback},
    selection::{
        SelectionDriver, SelectionEffect, SelectionKind, SelectionOutcome, SelectionReply,
    },
};

#[napi(string_enum = "lowercase")]
pub enum OfficeSelectionKind {
    Mode,
    Model,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeSelectionEffect {
    InspectPane,
    AuditRequest,
    SelectMode,
    SetMux,
    ConfigureModel,
    RetireConfig,
    WarmModel,
    ClaimIntent,
    Launch,
    Rollback,
    PreserveUnconfirmed,
    AcceptMode,
    HoldMode,
    RestoreMode,
    RestoreMux,
    Persist,
    Project,
    Notify,
    Survivors,
    AuditSuccess,
    AuditFailure,
}

impl From<SelectionEffect> for OfficeSelectionEffect {
    fn from(effect: SelectionEffect) -> Self {
        use OwnerRestartEffect::*;
        use SelectionEffect::*;
        match effect {
            InspectPane => Self::InspectPane,
            AuditRequest => Self::AuditRequest,
            SelectMode => Self::SelectMode,
            SetMux => Self::SetMux,
            ConfigureModel => Self::ConfigureModel,
            RetireConfig => Self::RetireConfig,
            WarmModel => Self::WarmModel,
            Restart(ClaimIntent) => Self::ClaimIntent,
            Restart(Launch) => Self::Launch,
            Restart(Rollback) => Self::Rollback,
            Restart(PreserveUnconfirmed) => Self::PreserveUnconfirmed,
            AcceptMode => Self::AcceptMode,
            HoldMode => Self::HoldMode,
            RestoreMode => Self::RestoreMode,
            RestoreMux => Self::RestoreMux,
            Persist => Self::Persist,
            Project => Self::Project,
            Notify => Self::Notify,
            Survivors => Self::Survivors,
            AuditSuccess => Self::AuditSuccess,
            AuditFailure => Self::AuditFailure,
        }
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeSelectionReply {
    Completed,
    Refused,
    Failed,
    DispatchUnconfirmed,
    Busy,
    Stale,
}

impl From<OfficeSelectionReply> for SelectionReply {
    fn from(reply: OfficeSelectionReply) -> Self {
        use OfficeSelectionReply::*;
        match reply {
            Completed => Self::Observed(OwnerRestartFeedback::Completed),
            Refused => Self::Observed(OwnerRestartFeedback::Refused),
            Failed => Self::Observed(OwnerRestartFeedback::Failed),
            DispatchUnconfirmed => Self::Observed(OwnerRestartFeedback::DispatchUnconfirmed),
            Busy => Self::Busy,
            Stale => Self::Stale,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeSelectionOutcome {
    pub status: String,
    pub failed: Option<OfficeSelectionEffect>,
}

impl From<SelectionOutcome> for OfficeSelectionOutcome {
    fn from(outcome: SelectionOutcome) -> Self {
        use SelectionOutcome::*;
        let (status, failed) = match outcome {
            Started => ("started", None),
            Configured => ("configured", None),
            Restored => ("restored", None),
            Held => ("held", None),
            Stale => ("stale", None),
            Busy => ("busy", None),
            Failed(effect) => ("failed", Some(effect.into())),
        };
        Self {
            status: status.into(),
            failed,
        }
    }
}

type Effects = ThreadsafeFunction<
    OfficeSelectionEffect,
    Promise<OfficeSelectionReply>,
    OfficeSelectionEffect,
    Status,
    false,
>;

#[napi]
pub struct OfficeSelectionDriver {
    generation: u32,
    driver: SelectionDriver,
}

#[napi]
impl OfficeRuntimeFlights {
    #[napi]
    pub fn claim_selection(
        &mut self,
        id: Utf16String,
        kind: OfficeSelectionKind,
    ) -> Option<OfficeSelectionDriver> {
        let kind = match kind {
            OfficeSelectionKind::Mode => SelectionKind::Mode,
            OfficeSelectionKind::Model => SelectionKind::Model,
        };
        let (generation, driver) = self.0.claim_selection(id.to_vec(), kind)?;
        Some(OfficeSelectionDriver { generation, driver })
    }
}

#[napi]
impl OfficeSelectionDriver {
    #[napi(getter)]
    pub fn generation(&self) -> u32 {
        self.generation
    }

    #[napi]
    pub async fn run(&self, effects: Effects) -> Result<OfficeSelectionOutcome> {
        let effects = &effects;
        let outcome = self
            .driver
            .run(|step| async move {
                let reply = effects.call_async_catch(step.into()).await?.await?;
                Ok::<_, napi::Error>(SelectionReply::from(reply))
            })
            .await?;
        Ok(outcome.into())
    }
}
