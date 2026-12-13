//! Bounded private request from the plan sampler.
use reverie_contracts::{
    plan_usage_history_v1::{MAX_FILE_BYTES, MAX_REQUEST_BYTES, Request},
    subscription_profiles_v1::{Refusal, Response},
};

pub fn refresh(raw: &[u8]) -> Result<Response, Refusal> {
    if raw.len() > MAX_REQUEST_BYTES {
        return Err(Refusal::RequestBound);
    }
    let request: Request = serde_json::from_slice(raw).map_err(|_| Refusal::RequestSchema)?;
    let body = serde_json::to_vec(&reverie_store::plan_usage_history::refresh(request))
        .map_err(|_| Refusal::ResponseBound)?;
    if body.len() > 2 * MAX_FILE_BYTES + 1024 {
        return Err(Refusal::ResponseBound);
    }
    Ok(Response { status: 200, body })
}
