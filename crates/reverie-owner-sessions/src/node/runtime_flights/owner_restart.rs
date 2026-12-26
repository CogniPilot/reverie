//! Drive one checked owner restart without transferring its JavaScript resources.
use napi::{Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction};
use napi_derive::napi;
use reverie_core::runtime_flights::owner_restart::{
    OwnerRestartEffect, OwnerRestartFeedback, OwnerRestartOutcome, OwnerRestartStep,
    OwnerRestartTransition,
};

#[napi(string_enum = "kebab-case")]
pub enum OfficeOwnerRestartEffect {
    ClaimIntent,
    Launch,
    Rollback,
    PreserveUnconfirmed,
}

impl From<OwnerRestartEffect> for OfficeOwnerRestartEffect {
    fn from(effect: OwnerRestartEffect) -> Self {
        match effect {
            OwnerRestartEffect::ClaimIntent => Self::ClaimIntent,
            OwnerRestartEffect::Launch => Self::Launch,
            OwnerRestartEffect::Rollback => Self::Rollback,
            OwnerRestartEffect::PreserveUnconfirmed => Self::PreserveUnconfirmed,
        }
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeOwnerRestartFeedback {
    Completed,
    Refused,
    Failed,
    DispatchUnconfirmed,
}

impl From<OfficeOwnerRestartFeedback> for OwnerRestartFeedback {
    fn from(feedback: OfficeOwnerRestartFeedback) -> Self {
        match feedback {
            OfficeOwnerRestartFeedback::Completed => Self::Completed,
            OfficeOwnerRestartFeedback::Refused => Self::Refused,
            OfficeOwnerRestartFeedback::Failed => Self::Failed,
            OfficeOwnerRestartFeedback::DispatchUnconfirmed => Self::DispatchUnconfirmed,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeOwnerRestartOutcome {
    pub restarted: bool,
    pub failed: Option<OfficeOwnerRestartEffect>,
}

impl From<OwnerRestartOutcome> for OfficeOwnerRestartOutcome {
    fn from(outcome: OwnerRestartOutcome) -> Self {
        use OwnerRestartOutcome::*;
        Self {
            restarted: outcome == Started,
            failed: match outcome {
                Failed(effect) => Some(effect.into()),
                Started | Refused => None,
            },
        }
    }
}

type Effects = ThreadsafeFunction<
    OfficeOwnerRestartEffect,
    Promise<OfficeOwnerRestartFeedback>,
    OfficeOwnerRestartEffect,
    Status,
    false,
>;

#[napi]
pub async fn office_run_owner_restart(effect: Effects) -> Result<OfficeOwnerRestartOutcome> {
    let mut step = OwnerRestartStep::ClaimIntent;
    loop {
        let feedback = effect.call_async_catch(step.effect().into()).await?.await?;
        match step.advance(feedback.into()) {
            OwnerRestartTransition::Apply(next) => step = next,
            OwnerRestartTransition::Finished(outcome) => return Ok(outcome.into()),
        }
    }
}
