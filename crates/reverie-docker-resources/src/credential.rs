//! Verify an installed worker credential digest without exposing the issuer key.
use crate::error::{Error, Result, need};
use reverie_contracts::docker_worker_credential::{WorkerBinding, WorkerCredentialIssuer, hex32};
use serde::{Deserialize, Serialize};
use std::io::Read;
use zeroize::Zeroizing;

const MAX_REQUEST_BYTES: usize = 2048;
const INVALID: &str = "BOXED_WORKER_CREDENTIAL_INPUT";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Issuer<'a> {
    version: u8,
    purpose: &'a str,
    instance_id: &'a str,
    key: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request<'a> {
    version: u8,
    purpose: &'a str,
    #[serde(borrow)]
    issuer: Issuer<'a>,
    binding: WorkerBinding,
    observed_token_digest: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Receipt<'a> {
    version: u8,
    purpose: &'static str,
    binding: &'a WorkerBinding,
}

impl Request<'_> {
    fn verify(&self) -> Result<Receipt<'_>> {
        need(
            self.version == 1
                && self.purpose == "reverie-boxed-worker-credential-check-v1"
                && self.issuer.version == 1
                && self.issuer.purpose == "reverie-docker-worker-key-v1",
            INVALID,
        )?;
        let key = Zeroizing::new(hex32(self.issuer.key).ok_or(Error::Refused(INVALID))?);
        let observed = hex32(self.observed_token_digest).ok_or(Error::Refused(INVALID))?;
        let issuer = WorkerCredentialIssuer::new(self.issuer.instance_id.to_owned(), key.as_ref())
            .map_err(|_| Error::Refused(INVALID))?;
        need(
            issuer
                .matches_digest(&self.binding, &observed)
                .map_err(|_| Error::Refused(INVALID))?,
            "BOXED_WORKER_CREDENTIAL_MISMATCH",
        )?;
        Ok(Receipt {
            version: 1,
            purpose: "reverie-boxed-worker-credential-verified-v1",
            binding: &self.binding,
        })
    }
}

pub(crate) fn verify(input: impl Read) -> Result<String> {
    let mut bytes = Zeroizing::new(Vec::new());
    input
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    need(bytes.len() <= MAX_REQUEST_BYTES, INVALID)?;
    let request: Request<'_> =
        serde_json::from_slice(&bytes).map_err(|_| Error::Refused(INVALID))?;
    let receipt = request.verify()?;
    serde_json::to_string(&receipt).map_err(|_| Error::Refused(INVALID))
}

#[cfg(test)]
mod tests;
