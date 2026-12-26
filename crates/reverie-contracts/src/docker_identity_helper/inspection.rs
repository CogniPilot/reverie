use super::configuration::{host_policy, plan_modes};
use super::{
    CHANGED, CONTEXT, INPUT_LIMIT, Result, SECURITY, UNCONFIRMED, context_mount, context_source,
    one,
};
use crate::docker_worker_credential::hex32;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashSet;

const SCOPE_SECURITY: &str = "DOCKER_PLAN_INSTALL_HELPER_SECURITY_CHANGED";
const HOME_CHANGED: &str = "DOCKER_IDENTITY_HELPER_HOME_CHANGED";
const CONTAINER_FIELDS: &[&str] = &[
    "User",
    "Entrypoint",
    "Cmd",
    "Env",
    "OpenStdin",
    "StdinOnce",
    "Tty",
];

/// Verify an observed helper against its contained create configuration.
pub fn inspect(id: &str, configuration: &str, observation: &str) -> Result<Value> {
    let raw = exact(id, observation)?;
    if configuration.len() > INPUT_LIMIT {
        return Err(CHANGED);
    }
    let wanted: Value = serde_json::from_str(configuration).map_err(|_| CHANGED)?;
    let actual = &raw["Config"];
    if !same_required(&raw, &wanted, &["Image"])
        || !same_required(actual, &wanted, CONTAINER_FIELDS)
        || !labels_match(&actual["Labels"], &wanted["Labels"])
    {
        return Err(CHANGED);
    }
    let host = &raw["HostConfig"];
    let requested = &wanted["HostConfig"];
    if !policy_matches(host, &host_policy()) || !isolated(host) {
        return Err(SECURITY);
    }
    if !binds_match(&raw["Mounts"], &requested["Mounts"]) {
        return Err(HOME_CHANGED);
    }
    match wanted["Cmd"][1].as_str() {
        Some("plan-install") => inspect_plan_security(actual, host, requested)?,
        Some("credential-install") => (),
        _ => return Err(CHANGED),
    }
    Ok(raw)
}

#[derive(Clone, Copy)]
pub enum RequiredState {
    Created,
    SuccessfulExit,
}

impl RequiredState {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "created" => Ok(Self::Created),
            "successful-exit" => Ok(Self::SuccessfulExit),
            _ => Err(UNCONFIRMED),
        }
    }

    pub fn confirm(self, observation: &Value) -> Result<()> {
        let state = &observation["State"];
        let idle = state["Running"] == false
            && state["Pid"] == 0
            && state["Restarting"] == false
            && state["Dead"] == false;
        let expected = match self {
            Self::Created => state["Status"] == "created",
            Self::SuccessfulExit => {
                state["Status"] == "exited"
                    && state["ExitCode"] == 0
                    && state["OOMKilled"] == false
                    && state["Paused"] == false
            }
        };
        if idle && expected {
            Ok(())
        } else {
            Err(UNCONFIRMED)
        }
    }
}

fn exact(id: &str, observation: &str) -> Result<Value> {
    let raw = one(observation, CHANGED)?;
    if hex32(id).is_none() || raw["Id"].as_str() != Some(id) {
        return Err(CHANGED);
    }
    Ok(raw)
}

fn same_required(actual: &Value, wanted: &Value, fields: &[&str]) -> bool {
    fields.iter().all(|field| {
        wanted
            .get(*field)
            .is_some_and(|expected| actual.get(*field) == Some(expected))
    })
}

fn labels_match(actual: &Value, wanted: &Value) -> bool {
    let (Some(actual), Some(wanted)) = (actual.as_object(), wanted.as_object()) else {
        return false;
    };
    actual.values().all(Value::is_string)
        && wanted
            .iter()
            .all(|(key, value)| actual.get(key) == Some(value))
}

fn policy_matches(observed: &Value, policy: &Value) -> bool {
    policy.as_object().is_some_and(|fields| {
        fields
            .iter()
            .all(|(key, expected)| observed.get(key) == Some(expected))
    })
}

fn isolated(host: &Value) -> bool {
    let restart = &host["RestartPolicy"];
    ["CapAdd", "Devices", "DeviceRequests", "VolumesFrom"]
        .iter()
        .all(|field| {
            let value = &host[*field];
            value.is_null() || value.as_array().is_some_and(Vec::is_empty)
        })
        && host["PidMode"] != "host"
        && host["IpcMode"] != "host"
        && host["AutoRemove"] != true
        && (*restart == json!({ "Name": "no", "MaximumRetryCount": 0 })
            || *restart == json!({ "Name": "no" }))
}

fn binds_match(observed: &Value, requested: &Value) -> bool {
    let (Some(observed), Some(requested)) = (observed.as_array(), requested.as_array()) else {
        return false;
    };
    if observed.len() != requested.len() {
        return false;
    }
    let mut destinations = HashSet::new();
    observed.iter().all(|actual| {
        let (Some(target), Some(source), Some(writable)) = (
            actual["Destination"].as_str(),
            actual["Source"].as_str(),
            actual["RW"].as_bool(),
        ) else {
            return false;
        };
        actual["Type"] == "bind"
            && destinations.insert(target)
            && requested.iter().any(|wanted| {
                wanted["Source"] == source
                    && wanted["Target"] == target
                    && wanted["ReadOnly"] == !writable
            })
    })
}

fn inspect_plan_security(actual: &Value, host: &Value, requested: &Value) -> Result<()> {
    let fixed = actual["WorkingDir"] == "/"
        && actual["Healthcheck"]["Test"] == json!(["NONE"])
        && policy_matches(host, &Value::Object(plan_modes()));
    let Some(source) = host["Mounts"].as_array() else {
        return Err(SCOPE_SECURITY);
    };
    let normalized = source
        .iter()
        .map(normalize_mount)
        .collect::<Option<Vec<_>>>();
    if !fixed || normalized.as_ref() != requested["Mounts"].as_array() {
        return Err(SCOPE_SECURITY);
    }
    Ok(())
}

fn normalize_mount(mount: &Value) -> Option<Value> {
    let mut mount = mount.as_object()?.clone();
    mount.entry("ReadOnly").or_insert(Value::Bool(false));
    Some(Value::Object(mount))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedPlanMaterial {
    payload_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    context_source: Option<String>,
}

/// Recover fixed configuration inputs from the previously selected helper.
/// This evidence alone cannot confirm the configuration or acknowledge an install.
pub fn recorded_plan_material(id: &str, observation: &str) -> Result<RecordedPlanMaterial> {
    let raw = exact(id, observation)?;
    let command = raw["Config"]["Cmd"].as_array().ok_or(UNCONFIRMED)?;
    if command.len() != 14
        || !command.iter().all(Value::is_string)
        || command[6] != "--payload-digest"
    {
        return Err(UNCONFIRMED);
    }
    let digest = command[7]
        .as_str()
        .filter(|digest| hex32(digest).is_some())
        .ok_or(UNCONFIRMED)?;
    let mounts = raw["HostConfig"]["Mounts"].as_array().ok_or(UNCONFIRMED)?;
    if mounts.len() > 2 || !mounts.iter().all(Value::is_object) {
        return Err(UNCONFIRMED);
    }
    let context = recorded_context(mounts)?;
    Ok(RecordedPlanMaterial {
        payload_digest: digest.into(),
        context_source: context.map(str::to_owned),
    })
}

fn recorded_context(mounts: &[Value]) -> Result<Option<&str>> {
    let mut candidates = mounts.iter().filter(|mount| mount["Target"] == CONTEXT);
    let Some(mount) = candidates.next() else {
        return Ok(None);
    };
    let source = mount["Source"]
        .as_str()
        .filter(|source| context_source(source))
        .ok_or(UNCONFIRMED)?;
    if candidates.next().is_some() || *mount != context_mount(source) {
        return Err(UNCONFIRMED);
    }
    Ok(Some(source))
}
