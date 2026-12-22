//! The installed storage holder's fixed configuration and Engine identity.
use reverie_core::ids::ContainerId;
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const CHANGED: &str = "DOCKER_STORAGE_HOLDER_CHANGED";
const SECURITY: &str = "DOCKER_STORAGE_HOLDER_SECURITY_CHANGED";
const MOUNTS: &str = "DOCKER_STORAGE_HOLDER_MOUNT_CHANGED";

pub struct HolderScope<'a> {
    pub image: &'a str,
    pub operation: &'a str,
    pub employee: &'a str,
    pub box_id: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Source {
    config: SourceConfig,
    mounts: Vec<Mount>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SourceConfig {
    user: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Mount {
    #[serde(rename = "Type")]
    kind: String,
    source: String,
    destination: String,
    #[serde(rename = "RW")]
    read_write: bool,
}

pub fn configuration(source: &str, scope: HolderScope<'_>) -> Result<Value, &'static str> {
    let source: Source = serde_json::from_str(source).map_err(|_| CHANGED)?;
    let home = bind(&source.mounts, "/home/agent", "/run/reverie-worker-home")?;
    let nix = bind(&source.mounts, "/nix", "/run/reverie-worker-nix")?;
    const MEMORY: u64 = 16 * 1024 * 1024;
    Ok(json!({
        "Image": scope.image,
        "User": source.config.user,
        "Entrypoint": ["/bin/reverie-docker-resources"],
        "Cmd": ["hold-storage"],
        "Labels": {
            "reverie.box.storage.operation": scope.operation,
            "reverie.box.storage.box": scope.box_id,
            "reverie.box.storage.employee": scope.employee,
        },
        "HostConfig": {
            "Privileged": false,
            "ReadonlyRootfs": true,
            "CapDrop": ["ALL"],
            "SecurityOpt": ["no-new-privileges"],
            "NetworkMode": "none",
            "RestartPolicy": {"Name":"no"},
            "Memory": MEMORY,
            "MemorySwap": MEMORY,
            "PidsLimit": 8,
            "Mounts": [home, nix],
        },
    }))
}

fn bind(mounts: &[Mount], destination: &str, target: &str) -> Result<Value, &'static str> {
    const REQUIRED: &str = "DOCKER_STORAGE_PRIVATE_BIND_REQUIRED";
    let mut selected = mounts
        .iter()
        .filter(|mount| mount.destination == destination);
    let mount = selected.next().ok_or(REQUIRED)?;
    if selected.next().is_some() || mount.kind != "bind" || !mount.read_write {
        return Err(REQUIRED);
    }
    Ok(json!({
        "Type":"bind", "Source":mount.source, "Target":target,
        "ReadOnly":true, "BindOptions":{"Propagation":"rprivate"},
    }))
}

pub fn inspect(wire: &str, id: &ContainerId, expected: &Value) -> Result<Value, &'static str> {
    let [raw]: [Value; 1] = serde_json::from_str(wire).map_err(|_| CHANGED)?;
    let config = raw
        .get("Config")
        .and_then(Value::as_object)
        .ok_or(CHANGED)?;
    let host = raw
        .get("HostConfig")
        .filter(|host| host.is_object())
        .ok_or(CHANGED)?;
    let labels = expected["Labels"].as_object().ok_or(CHANGED)?;
    if raw["Id"].as_str() != Some(id.as_str())
        || raw.get("Image") != expected.get("Image")
        || ["User", "Entrypoint", "Cmd"]
            .iter()
            .any(|key| config.get(*key) != expected.get(*key))
        || !labels
            .iter()
            .all(|(key, value)| raw["Config"]["Labels"].get(key) == Some(value))
    {
        return Err(CHANGED);
    }
    let desired = &expected["HostConfig"];
    if [
        "Privileged",
        "ReadonlyRootfs",
        "NetworkMode",
        "Memory",
        "MemorySwap",
        "PidsLimit",
    ]
    .iter()
    .any(|key| host.get(*key) != desired.get(*key))
    {
        return Err(CHANGED);
    }
    verify_security(host)?;
    verify_mounts(&raw["Mounts"], &desired["Mounts"])?;
    Ok(raw)
}

fn verify_security(host: &Value) -> Result<(), &'static str> {
    let no_extensions = ["CapAdd", "Devices", "DeviceRequests", "VolumesFrom"]
        .iter()
        .all(|key| {
            host.get(*key)
                .is_none_or(|value| value.is_null() || value.as_array().is_some_and(Vec::is_empty))
        });
    if host["CapDrop"] != json!(["ALL"])
        || host["SecurityOpt"] != json!(["no-new-privileges"])
        || !no_extensions
        || host["PidMode"] == "host"
        || host["IpcMode"] == "host"
        || host["AutoRemove"] == true
        || ![
            json!({"Name":"no"}),
            json!({"Name":"no","MaximumRetryCount":0}),
        ]
        .contains(&host["RestartPolicy"])
    {
        return Err(SECURITY);
    }
    Ok(())
}

fn verify_mounts(actual: &Value, expected: &Value) -> Result<(), &'static str> {
    let actual = actual
        .as_array()
        .filter(|mounts| mounts.len() == 2)
        .ok_or(MOUNTS)?;
    let expected = expected
        .as_array()
        .filter(|mounts| mounts.len() == 2)
        .ok_or(MOUNTS)?;
    if expected.iter().all(|wanted| {
        actual
            .iter()
            .filter(|mount| {
                mount["RW"] == false
                    && mount["Source"]
                        .as_str()
                        .zip(wanted["Source"].as_str())
                        .is_some_and(|(seen, source)| seen == source)
                    && mount["Destination"]
                        .as_str()
                        .zip(wanted["Target"].as_str())
                        .is_some_and(|(seen, target)| seen == target)
            })
            .count()
            == 1
    }) {
        Ok(())
    } else {
        Err(MOUNTS)
    }
}
