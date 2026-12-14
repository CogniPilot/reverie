//! Node adapter for persisted provider recipe and native thread codecs.
use napi::Result;
use napi_derive::napi;
use reverie_contracts::{
    docker_worker_source::{self, Protocol, Source},
    native_thread::{Profile, RebootProtocol},
};

fn invalid() -> napi::Error {
    napi::Error::from_reason("Invalid Docker provider source data")
}

#[napi]
pub fn office_docker_recipe_fields() -> Vec<String> {
    docker_worker_source::RECIPE_FIELDS
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[napi]
pub fn office_docker_source(
    employee: String,
    saved: String,
    protocol: String,
) -> Result<OfficeDockerSource> {
    let protocol: Protocol = serde_json::from_str(&protocol).map_err(|_| invalid())?;
    let source = Source::parse(&employee, &saved, protocol).map_err(|_| invalid())?;
    Ok(OfficeDockerSource { source })
}

#[napi]
pub fn office_docker_recipe_digest(wire: String, profile: Option<String>) -> Result<String> {
    let profile = profile.as_deref().map(known).transpose()?;
    docker_worker_source::runtime_recipe_digest(&wire, profile).map_err(|_| invalid())
}

#[napi]
pub fn office_native_thread_read(profile: String, state: String) -> Result<Option<String>> {
    known(&profile)?.read_json(&state).map_err(|_| invalid())
}

#[napi]
pub fn office_native_thread_launch(
    profile: String,
    state: String,
    target: String,
) -> Result<String> {
    known(&profile)?
        .launch_json(&state, &target)
        .map_err(|_| invalid())
}

#[napi]
pub fn office_native_reboot_selection(state: String, protocol: String) -> Result<Option<String>> {
    let protocol: RebootProtocol = serde_json::from_str(&protocol).map_err(|_| invalid())?;
    protocol.selection_json(&state).map_err(|_| invalid())
}

fn known(profile: &str) -> Result<Profile> {
    Profile::from_name(profile).ok_or_else(invalid)
}

#[napi]
pub struct OfficeDockerSource {
    source: Source,
}

#[napi]
impl OfficeDockerSource {
    #[napi]
    pub fn launch_digest(&self) -> String {
        self.source.launch_digest()
    }

    #[napi]
    pub fn provider_digest(&self) -> String {
        self.source.provider_digest()
    }

    #[napi]
    pub fn legacy_matches(&self, original: String) -> bool {
        self.source.legacy_matches(&original)
    }
}
