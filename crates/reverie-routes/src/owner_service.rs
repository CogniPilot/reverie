//! Internal named service verification over the private Office handler channel.
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    account: String,
    token: String,
}

pub(crate) fn verify(input: &[u8]) -> Result<Vec<u8>, &'static str> {
    let request: Request = serde_json::from_slice(input).map_err(|_| "INVALID_INPUT")?;
    if request.account.len() > 4096 {
        return Err("INVALID_INPUT");
    }
    let principal =
        reverie_store::owner_account::verify_service(Path::new(&request.account), &request.token)
            .map_err(|_| "OWNER_ACCOUNT_UNAVAILABLE")?;
    serde_json::to_vec(&principal).map_err(|_| "OWNER_ACCOUNT_UNAVAILABLE")
}
