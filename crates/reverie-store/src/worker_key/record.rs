//! Preserve the canonical `worker-identity.json` already used by boxed offices.
use crate::error::{Result, StoreError, StoreFault, need};
use reverie_contracts::docker_worker_credential::hex32;
use serde::{Deserialize, Serialize};
use std::{fmt::Write, io};
use uuid::{Builder, Uuid};
use zeroize::{Zeroize, Zeroizing};

const PURPOSE: &str = "reverie-docker-worker-key-v1";

pub(super) struct Identity {
    pub(super) instance: String,
    pub(super) key: Zeroizing<[u8; 32]>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    version: u8,
    purpose: String,
    instance_id: String,
    key: String,
}

impl Drop for Record {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl Identity {
    pub(super) fn generate() -> Result<Self> {
        let mut bytes = [0; 16];
        fill(&mut bytes)?;
        let mut key = Zeroizing::new([0; 32]);
        fill(key.as_mut())?;
        Ok(Self {
            instance: Builder::from_random_bytes(bytes).into_uuid().to_string(),
            key,
        })
    }

    pub(super) fn decode(bytes: &[u8]) -> Result<Self> {
        let record: Record = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        need(
            record.version == 1 && record.purpose == PURPOSE,
            StoreFault::PrivateFile,
        )?;
        need(
            Uuid::parse_str(&record.instance_id)
                .is_ok_and(|id| id.to_string() == record.instance_id),
            StoreFault::PrivateFile,
        )?;
        need(
            record.encode()?.as_slice() == bytes,
            StoreFault::PrivateFile,
        )?;
        let key = Zeroizing::new(hex32(&record.key).ok_or_else(invalid)?);
        Ok(Self {
            instance: record.instance_id.clone(),
            key,
        })
    }

    pub(super) fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        Record {
            version: 1,
            purpose: PURPOSE.to_owned(),
            instance_id: self.instance.clone(),
            key: self.key_hex(),
        }
        .encode()
    }

    pub(super) fn key_hex(&self) -> String {
        let mut text = String::with_capacity(64);
        for byte in self.key.iter() {
            let _ = write!(text, "{byte:02x}");
        }
        text
    }
}

impl Record {
    fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        serde_json::to_vec(self)
            .map(Zeroizing::new)
            .map_err(|_| invalid())
    }
}

fn invalid() -> StoreError {
    StoreError::Refused(StoreFault::PrivateFile)
}

fn fill(bytes: &mut [u8]) -> Result<()> {
    getrandom::getrandom(bytes)
        .map_err(|_| StoreError::io(io::Error::other("worker issuer randomness unavailable")))
}
