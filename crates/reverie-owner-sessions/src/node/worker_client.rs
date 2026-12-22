//! Paired-office adapter for protected worker capsule observations and wire checks.
use napi::{Error, Result};
use napi_derive::napi;
use reverie_worker_client_manifest::{CredentialReadback, Readback, inspect};
use serde::Serialize;
use std::path::Path;

#[napi]
pub fn office_inspect_worker_client(
    root: String,
    digest: String,
    node_major: u8,
) -> Result<String> {
    let observation = inspect(Path::new(&root), &digest)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode(&observation.readback(node_major))
}

#[napi]
pub fn office_parse_worker_client(wire: String, digest: String) -> Result<String> {
    encode(
        &Readback::installed(&wire, &digest)
            .map_err(|error| Error::from_reason(error.to_string()))?,
    )
}

#[napi]
pub fn office_parse_worker_client_credential(
    wire: String,
    digest: String,
    session: String,
) -> Result<String> {
    encode(
        &CredentialReadback::parse(&wire, &digest, &session)
            .map_err(|error| Error::from_reason(error.to_string()))?,
    )
}

fn encode(frame: &impl Serialize) -> Result<String> {
    serde_json::to_string(frame)
        .map_err(|_| Error::from_reason("Worker client readback unconfirmed"))
}
