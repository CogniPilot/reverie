//! The exact guest account probe and its public, credential-free receipt.
pub mod cli;

use super::{Provider, plan_uuid};
use crate::boxed_provider::ENVIRONMENT;
use reverie_core::ids::ContainerId;
use serde::{Deserialize, Serialize};

pub const ROLE: &str = "plan-account-status";
const PURPOSE: &str = "reverie-plan-account-status-v1";

pub struct Probe {
    manifest: String,
    operation: String,
    projection: String,
    provider: Provider,
}

impl Probe {
    pub fn parse(
        manifest: &str,
        operation: &str,
        projection: &str,
        provider: &str,
    ) -> Option<Self> {
        if !plan_uuid(operation)
            || ContainerId::parse(manifest).is_err()
            || ContainerId::parse(projection).is_err()
        {
            return None;
        }
        let provider = Provider::parse(provider)?;
        Some(Self {
            manifest: manifest.into(),
            operation: operation.into(),
            projection: projection.into(),
            provider,
        })
    }

    pub fn manifest(&self) -> &str {
        &self.manifest
    }
    pub fn operation(&self) -> &str {
        &self.operation
    }
    pub fn projection(&self) -> &str {
        &self.projection
    }
    pub fn provider(&self) -> Provider {
        self.provider
    }

    pub fn engine_arguments<'a>(&'a self, container: &'a ContainerId) -> Vec<&'a str> {
        let mut args = vec!["exec"];
        args.extend(ENVIRONMENT.iter().flat_map(|value| ["--env", value]));
        args.extend([
            "--workdir",
            "/",
            container.as_str(),
            "/opt/reverie-worker-client/bin/reverie",
            "worker-client",
            ROLE,
            "--expected-digest",
            self.manifest(),
            "--operation",
            self.operation(),
            "--projection-digest",
            self.projection(),
            "--provider",
            self.provider.as_str(),
        ]);
        args
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EngineProbe {
    client_manifest_digest: String,
    operation_id: String,
    projection_digest: String,
    container_id: String,
    provider: String,
}

pub fn engine_arguments(wire: &str) -> Option<Vec<String>> {
    if wire.len() > 1024 {
        return None;
    }
    let value: EngineProbe = serde_json::from_str(wire).ok()?;
    let container = ContainerId::parse(&value.container_id).ok()?;
    let probe = Probe::parse(
        &value.client_manifest_digest,
        &value.operation_id,
        &value.projection_digest,
        &value.provider,
    )?;
    Some(
        probe
            .engine_arguments(&container)
            .into_iter()
            .map(str::to_owned)
            .collect(),
    )
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    version: u8,
    purpose: String,
    provider: Provider,
    authenticated: bool,
}

impl Status {
    pub fn authenticated(provider: Provider) -> Self {
        Self {
            version: 1,
            purpose: PURPOSE.into(),
            provider,
            authenticated: true,
        }
    }

    pub fn confirmed(wire: &str, provider: &str) -> bool {
        wire.len() <= 1024
            && serde_json::from_str::<Self>(wire).is_ok_and(|value| {
                value.version == 1
                    && value.purpose == PURPOSE
                    && value.authenticated
                    && value.provider.as_str() == provider
            })
    }
}
