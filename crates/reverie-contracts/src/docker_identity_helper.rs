//! Fixed Docker identity helpers shared by credential installation and plan replacement.
//! Configurations and observations describe containers; issuing an effect requires a journal.
mod configuration;
mod inspection;

use serde_json::Value;

pub use configuration::configuration;
pub use inspection::{RecordedPlanMaterial, RequiredState, inspect, recorded_plan_material};

const INPUT_LIMIT: usize = 1024 * 1024;
const UNCONFIRMED: &str = "DOCKER_PLAN_INSTALL_UNCONFIRMED";
const CHANGED: &str = "DOCKER_IDENTITY_HELPER_CHANGED";
const SECURITY: &str = "DOCKER_IDENTITY_HELPER_SECURITY_CHANGED";
const HOME: &str = "/home/agent";
const CONTEXT: &str = "/run/reverie-plan-context";

type Result<T> = std::result::Result<T, &'static str>;

fn one(wire: &str, refusal: &'static str) -> Result<Value> {
    if wire.len() > INPUT_LIMIT {
        return Err(refusal);
    }
    let [value]: [Value; 1] = serde_json::from_str(wire).map_err(|_| refusal)?;
    value.is_object().then_some(value).ok_or(refusal)
}

fn context_source(path: &str) -> bool {
    path.starts_with('/')
        && path.encode_utf16().count() <= 4096
        && !path.contains(['\0', '\r', '\n'])
        && !path.split('/').any(|part| part == "..")
}

fn context_mount(path: &str) -> Value {
    serde_json::json!({
        "Type": "bind",
        "Source": path,
        "Target": CONTEXT,
        "ReadOnly": true,
        "BindOptions": { "Propagation": "rprivate", "NonRecursive": true },
    })
}

#[cfg(test)]
mod tests;
