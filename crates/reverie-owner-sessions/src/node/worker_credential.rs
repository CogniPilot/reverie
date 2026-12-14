//! Node transport for the Rust worker credential issuer and request proof.
use crate::worker_requests::{RequestEvidence, WorkerRequest, WorkerRequests};
use napi::bindgen_prelude::{Function, Uint8Array};
use napi_derive::napi;
use reverie_contracts::docker_worker_credential::{WorkerBinding, hex32};

fn invalid() -> napi::Error {
    napi::Error::from_reason("Docker worker credential refused")
}

#[napi]
pub struct OfficeWorkerCredentials {
    issuer: Option<WorkerRequests>,
}

#[napi]
impl OfficeWorkerCredentials {
    #[napi(constructor)]
    pub fn new(instance_id: String, key: Uint8Array) -> napi::Result<Self> {
        Self::from_key(instance_id, key.as_ref())
    }

    #[napi]
    pub fn issue(&self, wire: String) -> napi::Result<String> {
        let issuer = self.issuer.as_ref().ok_or_else(invalid)?;
        let binding: WorkerBinding = serde_json::from_str(&wire).map_err(|_| invalid())?;
        issuer.issue(&binding).map_err(|_| invalid())
    }

    #[napi]
    pub fn present(&self, wire: String) -> Option<OfficeWorkerRequest> {
        let request = self
            .issuer
            .as_ref()?
            .present(&serde_json::from_str(&wire).ok()?)?;
        Some(OfficeWorkerRequest { request })
    }

    #[napi]
    pub fn matches_digest(&self, wire: String, digest: String) -> napi::Result<bool> {
        let issuer = self.issuer.as_ref().ok_or_else(invalid)?;
        let binding: WorkerBinding = serde_json::from_str(&wire).map_err(|_| invalid())?;
        let digest = hex32(&digest).ok_or_else(invalid)?;
        issuer
            .matches_digest(&binding, &digest)
            .map_err(|_| invalid())
    }

    #[napi]
    pub fn close(&mut self) {
        self.issuer = None;
    }
}

impl OfficeWorkerCredentials {
    pub(super) fn from_key(instance_id: String, key: &[u8]) -> napi::Result<Self> {
        let issuer = WorkerRequests::new(instance_id, key).map_err(|_| invalid())?;
        Ok(Self {
            issuer: Some(issuer),
        })
    }
}

#[napi]
pub struct OfficeWorkerRequest {
    request: WorkerRequest,
}

#[napi]
impl OfficeWorkerRequest {
    #[napi]
    pub fn binding(&self) -> napi::Result<String> {
        serde_json::to_string(self.request.binding()).map_err(|_| invalid())
    }

    #[napi]
    pub fn matches(&self, wire: String) -> bool {
        serde_json::from_str(&wire).is_ok_and(|binding| self.request.matches(&binding))
    }

    #[napi]
    pub fn current(
        &self,
        selected: Function<'_, (), Option<String>>,
        observe: Function<'_, (), Option<String>>,
    ) -> bool {
        self.request.current(
            || {
                let wire = selected.call(()).map_err(|_| ())?;
                wire.as_deref()
                    .map(serde_json::from_str)
                    .transpose()
                    .map_err(|_| ())
            },
            || evidence(&observe),
        )
    }

    #[napi]
    pub fn current_issuer(&self, observe: Function<'_, (), Option<String>>) -> bool {
        self.request.current_issuer(|| evidence(&observe))
    }
}

fn evidence(observe: &Function<'_, (), Option<String>>) -> Option<RequestEvidence> {
    observe
        .call(())
        .ok()
        .flatten()
        .and_then(|wire| serde_json::from_str(&wire).ok())
}
