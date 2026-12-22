//! Reconstruct and verify the fixed Engine scope of a plan source reader.
use crate::{office_worker_images::PLAN_SOURCE_READ_LABEL, plan_source_observation::INIT_LABEL};
use reverie_contracts::{
    boxed_provider::ENVIRONMENT, plan_move_status::valid_id, worker_image_switch::WorkerImageId,
};
use reverie_core::ids::ContainerId;
use reverie_worker_client_manifest::{NODE, valid_digest};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

mod account;
#[cfg(test)]
mod tests;
mod verify;

pub use account::retained_account_mount;

const CLIENT_LABEL: &str = "org.reverie.worker-client.manifest";
const IMAGE: &str = "DOCKER_PLAN_SOURCE_HOLDER_IMAGE_CHANGED";
const PATH: &str = "DOCKER_PLAN_SOURCE_HOLDER_PATH_INVALID";
const CONFIG: &str = "DOCKER_PLAN_SOURCE_HOLDER_CONFIGURATION_CHANGED";
const MAX_INSPECTION: usize = 1024 * 1024;
const MEMORY: u32 = 256 * 1024 * 1024;
const FIXED: &[&str] = &[
    "HOME=/home/agent",
    "PATH=/bin",
    "NODE_V8_COVERAGE",
    "NODE_COMPILE_CACHE",
    "NODE_EXTRA_CA_CERTS",
    "NODE_REPL_EXTERNAL_MODULE",
    "LD_DEBUG",
    "LD_DEBUG_OUTPUT",
    "LD_PROFILE",
    "LD_TRACE_LOADED_OBJECTS",
    "MALLOC_TRACE",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scope {
    image: String,
    manifest: String,
    box_id: String,
    move_id: String,
    employee: String,
    original: String,
    user: String,
    home: String,
    account: Option<String>,
}

pub struct Configuration {
    value: Value,
    manifest: String,
}

impl Configuration {
    pub fn from_inspection(scope: Scope, wire: &str) -> Result<Self, &'static str> {
        scope.validate()?;
        let (environment, mut labels) = observed_image(&scope, wire)?;
        if labels
            .get(PLAN_SOURCE_READ_LABEL)
            .is_none_or(|value| value != "v1")
        {
            return Err("DOCKER_PLAN_SOURCE_READ_UNSUPPORTED");
        }
        if labels.get(INIT_LABEL).is_none_or(|value| value != "v1") {
            return Err("DOCKER_PLAN_INIT_PROBE_UNSUPPORTED");
        }
        for (key, value) in [
            ("reverie.box.plan-source.box", &scope.box_id),
            ("reverie.box.plan-source.move", &scope.move_id),
            ("reverie.box.plan-source.employee", &scope.employee),
            ("reverie.box.plan-source.container", &scope.original),
        ] {
            labels.insert(key.into(), value.clone());
        }
        Ok(Self {
            value: engine_configuration(&scope, environment, &labels),
            manifest: scope.manifest,
        })
    }

    pub fn value(&self) -> &Value {
        &self.value
    }

    pub fn labels(&self) -> &Value {
        &self.value["Labels"]
    }

    pub(super) fn manifest(&self) -> &str {
        &self.manifest
    }

    pub fn observed_state(&self, id: &ContainerId, wire: &str) -> Result<Value, &'static str> {
        verify::state(&self.value, id, wire)
    }
}

impl Scope {
    fn validate(&self) -> Result<(), &'static str> {
        if !valid_digest(&self.manifest)
            || !valid_digest(&self.box_id)
            || WorkerImageId::parse(&self.image).is_err()
            || ContainerId::parse(&self.original).is_err()
            || !valid_id(&self.move_id)
            || !valid_id(&self.employee)
            || !numeric_user(&self.user)
        {
            return Err(CONFIG);
        }
        if !absolute(&self.home) || self.account.as_deref().is_some_and(|path| !absolute(path)) {
            return Err(PATH);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Image {
    id: String,
    config: ImageConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ImageConfig {
    env: Option<Vec<String>>,
    labels: Option<BTreeMap<String, String>>,
    volumes: Option<BTreeMap<String, Value>>,
}

fn observed_image(
    scope: &Scope,
    wire: &str,
) -> Result<(Vec<String>, BTreeMap<String, String>), &'static str> {
    if wire.len() > MAX_INSPECTION {
        return Err(IMAGE);
    }
    let [Image { id, config }]: [Image; 1] = serde_json::from_str(wire).map_err(|_| IMAGE)?;
    if config.volumes.is_some_and(|volumes| !volumes.is_empty()) {
        return Err("DOCKER_PLAN_SOURCE_HOLDER_IMAGE_VOLUMES");
    }
    let labels = config.labels.unwrap_or_default();
    if id != scope.image || labels.get(CLIENT_LABEL) != Some(&scope.manifest) {
        return Err(IMAGE);
    }
    Ok((environment(config.env.unwrap_or_default())?, labels))
}

fn environment(inherited: Vec<String>) -> Result<Vec<String>, &'static str> {
    let mut values = Vec::new();
    let mut slots = HashMap::new();
    if inherited.len() > 512 {
        return Err(IMAGE);
    }
    for entry in &inherited {
        let key = key(entry);
        if entry.encode_utf16().count() > 16384
            || !env_key(key)
            || slots.insert(key, values.len()).is_some()
        {
            return Err(IMAGE);
        }
        // The Engine retains bare keys in inspect and drops them at launch.
        values.push(key.to_owned());
    }
    for value in ENVIRONMENT.iter().chain(FIXED) {
        let name = key(value);
        let value = value.strip_suffix('=').unwrap_or(value).to_owned();
        if let Some(slot) = slots.get(name) {
            values[*slot] = value;
        } else {
            values.push(value);
        }
    }
    Ok(values)
}

fn key(entry: &str) -> &str {
    entry.split_once('=').map_or(entry, |(key, _)| key)
}

fn env_key(key: &str) -> bool {
    key.as_bytes().split_first().is_some_and(|(&first, tail)| {
        (first.is_ascii_alphabetic() || first == b'_')
            && tail.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
    })
}

fn numeric_user(user: &str) -> bool {
    user.split_once(':').is_some_and(|(uid, gid)| {
        let decimal = |text: &str| {
            text.parse::<u32>()
                .is_ok_and(|value| value.to_string() == text)
        };
        uid != "0" && decimal(uid) && decimal(gid)
    })
}

fn absolute(path: &str) -> bool {
    if path.encode_utf16().count() > 4096 || path.bytes().any(|b| b < 32 || b == 127) {
        return false;
    }
    path == "/"
        || path.strip_prefix('/').is_some_and(|suffix| {
            suffix
                .strip_suffix('/')
                .unwrap_or(suffix)
                .split('/')
                .all(|part| !matches!(part, "" | "." | ".."))
        })
}

fn engine_configuration(
    scope: &Scope,
    environment: Vec<String>,
    labels: &BTreeMap<String, String>,
) -> Value {
    let mut mounts = vec![read_only_bind(&scope.home, "/home/agent")];
    mounts.extend(
        scope
            .account
            .as_deref()
            .map(|source| read_only_bind(source, "/source-account")),
    );
    json!({
        "Image": scope.image,
        "User": scope.user,
        "Entrypoint": [NODE],
        // These bytes are part of the saved configuration digest for existing moves.
        "Cmd": ["--no-global-search-paths", "--no-addons", "--input-type=commonjs", "-e", "setInterval(() => {}, 1000);"],
        "WorkingDir": "/",
        "Env": environment,
        "Healthcheck": { "Test": ["NONE"] },
        "Labels": labels,
        "OpenStdin": false,
        "StdinOnce": false,
        "AttachStdin": false,
        "AttachStdout": false,
        "AttachStderr": false,
        "Tty": false,
        "HostConfig": {
            "Privileged": false, "ReadonlyRootfs": true, "CapDrop": ["ALL"],
            "SecurityOpt": ["no-new-privileges"], "NetworkMode": "none",
            "PidMode": "", "IpcMode": "private", "UTSMode": "", "UsernsMode": "",
            "AutoRemove": false, "RestartPolicy": { "Name": "no" },
            "LogConfig": { "Type": "none", "Config": {} },
            "Memory": MEMORY, "MemorySwap": MEMORY, "PidsLimit": 32,
            "Mounts": mounts,
        },
    })
}

fn read_only_bind(source: &str, target: &str) -> Value {
    json!({
        "Type": "bind", "Source": source, "Target": target, "ReadOnly": true,
        "BindOptions": { "Propagation": "rprivate", "NonRecursive": true },
    })
}
