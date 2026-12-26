//! Paired Office transport for the shared Docker identity helper contract.
use napi::{Error, Result};
use napi_derive::napi;
use reverie_contracts::docker_identity_helper;
use reverie_core::ids::ContainerId;

#[napi]
pub fn office_identity_helper_configuration(selection: String, image: String) -> Result<String> {
    docker_identity_helper::configuration(&selection, &image)
        .map(|value| value.to_string())
        .map_err(Error::from_reason)
}

#[napi]
pub fn office_identity_helper_inspect_arguments(id: String) -> Result<Vec<String>> {
    ContainerId::parse(&id).map_err(|_| Error::from_reason("DOCKER_IDENTITY_HELPER_CHANGED"))?;
    Ok(vec!["container".into(), "inspect".into(), id])
}

#[napi]
pub fn office_inspect_identity_helper(
    id: String,
    configuration: String,
    observation: String,
    state: Option<String>,
) -> Result<String> {
    let observation = docker_identity_helper::inspect(&id, &configuration, &observation)
        .map_err(Error::from_reason)?;
    if let Some(state) = state {
        docker_identity_helper::RequiredState::parse(&state)
            .and_then(|state| state.confirm(&observation))
            .map_err(Error::from_reason)?;
    }
    Ok(observation.to_string())
}

#[napi]
pub fn office_recorded_plan_helper_material(id: String, observation: String) -> Result<String> {
    let material = docker_identity_helper::recorded_plan_material(&id, &observation)
        .map_err(Error::from_reason)?;
    serde_json::to_string(&material)
        .map_err(|_| Error::from_reason("DOCKER_PLAN_INSTALL_UNCONFIRMED"))
}
