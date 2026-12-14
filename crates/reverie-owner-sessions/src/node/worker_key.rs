//! Office transport for the retained worker identity store.
use super::worker_credential::OfficeWorkerCredentials;
use napi_derive::napi;
use reverie_store::worker_key::WorkerKey;
use std::path::Path;

#[napi(object)]
pub struct OfficeWorkerRecoveryKey {
    pub instance_id: String,
    pub key: String,
}

#[napi]
pub struct OfficeWorkerKey {
    key: WorkerKey,
}

#[napi]
impl OfficeWorkerKey {
    #[napi(factory)]
    pub fn open(path: String) -> napi::Result<Self> {
        WorkerKey::open(Path::new(&path))
            .map(|key| Self { key })
            .map_err(refused)
    }

    #[napi(getter)]
    pub fn instance_id(&self) -> String {
        self.key.instance_id().to_owned()
    }

    #[napi]
    pub fn current(&self) -> bool {
        self.key.current()
    }

    #[napi]
    pub fn credentials(&self) -> napi::Result<OfficeWorkerCredentials> {
        OfficeWorkerCredentials::from_key(self.instance_id(), self.key.key().ok_or_else(changed)?)
    }

    #[napi]
    pub fn recovery_key(&self) -> napi::Result<OfficeWorkerRecoveryKey> {
        Ok(OfficeWorkerRecoveryKey {
            instance_id: self.instance_id(),
            key: self.key.recovery_key().ok_or_else(changed)?,
        })
    }

    #[napi]
    pub fn same_on_disk(&self) -> bool {
        self.key.same_on_disk()
    }

    #[napi]
    pub fn stamp(&self) -> String {
        self.key.stamp()
    }

    #[napi]
    pub fn close(&mut self) -> napi::Result<()> {
        self.key.close().map_err(refused)
    }
}

fn changed() -> napi::Error {
    napi::Error::from_reason("Private Docker runtime key changed")
}

fn refused(error: impl std::fmt::Display) -> napi::Error {
    napi::Error::from_reason(error.to_string())
}
