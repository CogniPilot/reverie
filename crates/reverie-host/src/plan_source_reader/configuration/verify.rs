use super::{CONFIG, MAX_INSPECTION};
use reverie_core::ids::ContainerId;
use serde_json::{Value, json};

const CHANGED: &str = "DOCKER_IDENTITY_HELPER_CHANGED";
const SECURITY: &str = "DOCKER_IDENTITY_HELPER_SECURITY_CHANGED";
const HOME: &str = "DOCKER_IDENTITY_HELPER_HOME_CHANGED";

pub(super) fn state(config: &Value, id: &ContainerId, wire: &str) -> Result<Value, &'static str> {
    if wire.len() > MAX_INSPECTION {
        return Err(CONFIG);
    }
    let [mut inspection]: [Value; 1] = serde_json::from_str(wire).map_err(|_| CONFIG)?;
    if inspection["Id"].as_str() != Some(id.as_str()) || inspection["Image"] != config["Image"] {
        return Err(CHANGED);
    }
    let actual = &inspection["Config"];
    let host = &inspection["HostConfig"];
    settings(config, actual)?;
    containment(&config["HostConfig"], host)?;
    mounts(&config["HostConfig"]["Mounts"], &inspection["Mounts"])?;
    let state = inspection["State"].take();
    state.is_object().then_some(state).ok_or(CONFIG)
}

fn settings(wanted: &Value, actual: &Value) -> Result<(), &'static str> {
    compare(
        wanted,
        actual,
        &[
            "User",
            "Entrypoint",
            "Cmd",
            "Env",
            "OpenStdin",
            "StdinOnce",
            "Tty",
        ],
        CHANGED,
    )?;
    compare(
        wanted,
        actual,
        &[
            "WorkingDir",
            "Healthcheck",
            "Labels",
            "AttachStdin",
            "AttachStdout",
            "AttachStderr",
        ],
        CONFIG,
    )?;
    match actual.get("Volumes") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Object(volumes)) if volumes.is_empty() => Ok(()),
        _ => Err(CONFIG),
    }
}

fn containment(wanted: &Value, actual: &Value) -> Result<(), &'static str> {
    compare(
        wanted,
        actual,
        &[
            "Privileged",
            "ReadonlyRootfs",
            "CapDrop",
            "SecurityOpt",
            "NetworkMode",
            "Memory",
            "MemorySwap",
            "PidsLimit",
        ],
        SECURITY,
    )?;
    compare(
        wanted,
        actual,
        &[
            "PidMode",
            "IpcMode",
            "UTSMode",
            "UsernsMode",
            "AutoRemove",
            "LogConfig",
            "Mounts",
        ],
        CONFIG,
    )?;
    if [
        "CapAdd",
        "Devices",
        "DeviceRequests",
        "VolumesFrom",
        "Binds",
        "GroupAdd",
    ]
    .iter()
    .any(|name| {
        !matches!(actual.get(name), None | Some(Value::Null))
            && !actual[name].as_array().is_some_and(Vec::is_empty)
    }) || !(actual["Tmpfs"].is_null()
        || actual["Tmpfs"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty))
        || !(actual["RestartPolicy"] == wanted["RestartPolicy"]
            || actual["RestartPolicy"] == json!({"Name": "no", "MaximumRetryCount": 0}))
    {
        return Err(SECURITY);
    }
    Ok(())
}

fn mounts(wanted: &Value, actual: &Value) -> Result<(), &'static str> {
    let wanted = wanted.as_array().ok_or(HOME)?;
    let actual = actual.as_array().ok_or(HOME)?;
    let matched = wanted.iter().all(|want| {
        let mut matching = actual
            .iter()
            .filter(|mounted| mounted["Destination"] == want["Target"]);
        matching.next().is_some_and(|mount| {
            mount["Type"] == "bind"
                && mount["Source"] == want["Source"]
                && mount["RW"].as_bool() == Some(false)
                && matching.next().is_none()
        })
    });
    (actual.len() == wanted.len() && matched)
        .then_some(())
        .ok_or(HOME)
}

fn compare(
    wanted: &Value,
    actual: &Value,
    keys: &[&str],
    error: &'static str,
) -> Result<(), &'static str> {
    keys.iter()
        .all(|key| actual.get(key) == wanted.get(key))
        .then_some(())
        .ok_or(error)
}
