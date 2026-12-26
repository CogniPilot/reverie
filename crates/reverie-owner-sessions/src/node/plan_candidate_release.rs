//! Connect the native candidate release to the installed guarded effects.
use std::sync::Arc;

use napi::{
    Error, Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_host::plan_candidate_release::{self, Candidate, Effect, Evidence, ReleaseError};

#[napi(object, object_to_js = false)]
pub struct OfficePlanCandidate {
    pub employee: String,
    pub candidate_employee: Option<String>,
    pub container: Option<String>,
    pub recorded_container: Option<String>,
    pub deployment: String,
    pub box_id: String,
}

impl From<OfficePlanCandidate> for Candidate {
    fn from(candidate: OfficePlanCandidate) -> Self {
        Self {
            employee: candidate.employee,
            candidate_employee: candidate.candidate_employee,
            container: candidate.container,
            recorded_container: candidate.recorded_container,
            deployment: candidate.deployment,
            box_id: candidate.box_id,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficePlanCandidateEffect {
    pub action: &'static str,
    pub arguments: Option<Vec<String>>,
}

#[napi(object, object_to_js = false)]
pub struct OfficePlanCandidateEvidence {
    pub kind: String,
    pub output: Option<String>,
    pub running: Option<bool>,
    pub provider: Option<String>,
    pub missing_tools: Option<bool>,
}

type InstalledEffects = ThreadsafeFunction<
    OfficePlanCandidateEffect,
    Promise<OfficePlanCandidateEvidence>,
    OfficePlanCandidateEffect,
    Status,
    false,
>;

#[napi]
pub async fn office_release_plan_candidate(
    candidate: OfficePlanCandidate,
    effects: InstalledEffects,
) -> Result<&'static str> {
    let effects = Arc::new(effects);
    plan_candidate_release::release(&candidate.into(), |action| {
        let effects = effects.clone();
        async move { effect(&effects, action).await }
    })
    .await
    .map(|result| result.code())
    .map_err(|error| match error {
        ReleaseError::Effect(error) => error,
        ReleaseError::Evidence => {
            Error::from_reason("The candidate laptop evidence is unavailable")
        }
        ReleaseError::StillRunning => {
            Error::from_reason("The candidate laptop is still running after it was stopped")
        }
        ReleaseError::StopUnconfirmed => {
            Error::from_reason("The candidate laptop's stopped state could not be confirmed")
        }
    })
}

async fn effect(effects: &InstalledEffects, action: Effect) -> Result<Evidence> {
    let effect = OfficePlanCandidateEffect {
        action: action.code(),
        arguments: action.arguments(),
    };
    let reply = effects.call_async_catch(effect).await?.await?;
    match (
        reply.kind.as_str(),
        reply.output,
        reply.running,
        reply.provider,
        reply.missing_tools,
    ) {
        ("engine", Some(output), None, None, None) => Ok(Evidence::Engine(output)),
        ("provider", None, Some(running), kind, None) => Ok(Evidence::Provider { running, kind }),
        ("provider-unavailable", None, None, None, None) => Ok(Evidence::ProviderUnavailable),
        ("tools", None, None, None, Some(missing)) => Ok(Evidence::WithoutTools(missing)),
        _ => Err(Error::from_reason(
            "The installed candidate effect refused or returned invalid evidence",
        )),
    }
}
