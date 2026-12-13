//! Bounded, side-effect-free plan destination assessment.
use reverie_contracts::{
    plan_fallback_v1::{MAX_BYTES, Reply, Request},
    subscription_profiles_v1::{Refusal, Response},
};
use reverie_core::plan_fallback::decide;

pub fn assess(raw: &[u8]) -> Result<Response, Refusal> {
    if raw.len() > MAX_BYTES {
        return Err(Refusal::RequestBound);
    }
    let request: Request = serde_json::from_slice(raw).map_err(|_| Refusal::RequestSchema)?;
    let plans: Vec<_> = request.plans.iter().map(Into::into).collect();
    let decision = decide(
        &plans,
        request.now,
        &request.policy.into(),
        request.selection.as_ref().map(Into::into),
    );
    let body = serde_json::to_vec(&Reply {
        refusals: decision
            .refusals
            .into_iter()
            .map(|reason| reason.map(Into::into))
            .collect(),
        destination: decision.destination.map(Into::into),
    })
    .map_err(|_| Refusal::ResponseBound)?;
    if body.len() > MAX_BYTES {
        return Err(Refusal::ResponseBound);
    }
    Ok(Response { status: 200, body })
}
