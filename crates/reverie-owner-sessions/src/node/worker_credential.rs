//! Node transport for the Rust worker credential issuer.
use napi::bindgen_prelude::Uint8Array;
use napi_derive::napi;
use reverie_contracts::docker_worker_credential::{
    WorkerBinding, WorkerCredentialIssuer, hex32, token_matches_digest,
};

fn invalid() -> napi::Error {
    napi::Error::from_reason("Docker worker credential refused")
}

#[napi]
pub struct OfficeWorkerCredentials {
    issuer: Option<WorkerCredentialIssuer>,
}

#[napi]
impl OfficeWorkerCredentials {
    #[napi(constructor)]
    pub fn new(instance_id: String, key: Uint8Array) -> napi::Result<Self> {
        let issuer =
            WorkerCredentialIssuer::new(instance_id, key.as_ref()).map_err(|_| invalid())?;
        Ok(Self {
            issuer: Some(issuer),
        })
    }

    #[napi]
    pub fn issue(&self, wire: String) -> napi::Result<String> {
        let issuer = self.issuer.as_ref().ok_or_else(invalid)?;
        let binding: WorkerBinding = serde_json::from_str(&wire).map_err(|_| invalid())?;
        issuer
            .issue(&binding)
            .map(|token| token.to_string())
            .map_err(|_| invalid())
    }

    #[napi]
    pub fn decode(&self, token: String) -> napi::Result<Option<String>> {
        let binding = self
            .issuer
            .as_ref()
            .and_then(|issuer| issuer.decode(&token));
        binding
            .map(|binding| serde_json::to_string(&binding).map_err(|_| invalid()))
            .transpose()
    }

    #[napi]
    pub fn close(&mut self) {
        self.issuer = None;
    }
}

#[napi]
pub fn office_worker_bindings_match(left: String, right: String) -> bool {
    let Ok(left) = serde_json::from_str::<WorkerBinding>(&left) else {
        return false;
    };
    serde_json::from_str::<WorkerBinding>(&right).is_ok_and(|right| right.valid() && left == right)
}

#[napi]
pub fn office_worker_digest_matches(token: String, observed: String) -> bool {
    hex32(&observed).is_some_and(|digest| token_matches_digest(&token, &digest))
}
