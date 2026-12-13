//! Bounded account limit assessment with no runtime effects.
use reverie_contracts::{
    plan_limits_v1::{MAX_BYTES, Request},
    subscription_profiles_v1::{Refusal, Response},
};

pub fn assess(raw: &[u8]) -> Result<Response, Refusal> {
    if raw.len() > MAX_BYTES {
        return Err(Refusal::RequestBound);
    }
    let request: Request = serde_json::from_slice(raw).map_err(|_| Refusal::RequestSchema)?;
    let body = serde_json::to_vec(&request.assess()).map_err(|_| Refusal::ResponseBound)?;
    if body.len() > MAX_BYTES {
        return Err(Refusal::ResponseBound);
    }
    Ok(Response { status: 200, body })
}
