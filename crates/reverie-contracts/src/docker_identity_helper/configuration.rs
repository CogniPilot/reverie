use super::{HOME, Result, UNCONFIRMED, context_mount, context_source, one};
use crate::docker_worker_credential::hex32;
use crate::plan_install_receipt::{decimal, placement};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;

const SCOPE: &str = "DOCKER_PLAN_INSTALL_SCOPE_CHANGED";
const IMAGE: &str = "DOCKER_IDENTITY_IMAGE_UNCONFIRMED";
const ENV: &str = "DOCKER_IDENTITY_IMAGE_ENV_UNKNOWN";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    version: u8,
    employee_id: String,
    operation_id: String,
    session_id: String,
    image_id: String,
    client_manifest_digest: String,
    box_id: String,
    container_id: Option<String>,
    account_projection: Option<String>,
    home: Home,
    plan: Option<Plan>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Home {
    source: String,
    user: String,
    dev: String,
    ino: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Plan {
    attempt: String,
    projection_digest: String,
    payload_digest: String,
    context_source: Option<String>,
}

struct Installer<'a> {
    identity_file: String,
    command: Vec<&'a str>,
    context: Option<&'a str>,
}

/// Produce the same Docker create data and configuration fingerprint for the
/// selected worker. Only the image's environment is inherited.
pub fn configuration(selection: &str, image: &str) -> Result<Value> {
    if selection.len() > 32 * 1024 {
        return Err(UNCONFIRMED);
    }
    let scope: Selection = serde_json::from_str(selection).map_err(|_| UNCONFIRMED)?;
    let image = one(image, IMAGE)?;
    if image["Id"].as_str() != Some(&scope.image_id) || !image["Config"].is_object() {
        return Err(IMAGE);
    }
    let environment = inherited(&image["Config"])?;
    if !decimal(&scope.home.dev) || !decimal(&scope.home.ino) {
        return Err(UNCONFIRMED);
    }
    let installer = scope.installer()?;
    let environment = merged_environment(environment, &scope.session_id, &installer.identity_file)?;
    let mut mounts = Vec::new();
    if let Some(path) = installer.context {
        mounts.push(context_mount(path));
    }
    mounts.push(json!({
        "Type": "bind",
        "Source": scope.home.source,
        "Target": HOME,
        "ReadOnly": false,
        "BindOptions": { "Propagation": "rprivate" },
    }));
    Ok(document(&scope, &installer.command, &environment, mounts))
}

impl Selection {
    fn installer(&self) -> Result<Installer<'_>> {
        let mut command = vec![
            "worker-client",
            "credential-install",
            "--expected-digest",
            &self.client_manifest_digest,
        ];
        let (identity_file, context) = match &self.plan {
            Some(plan) => {
                let install = self.plan_identity(plan)?;
                command[1] = "plan-install";
                command.extend([
                    "--projection-digest",
                    &plan.projection_digest,
                    "--payload-digest",
                    &plan.payload_digest,
                    "--attempt",
                    &plan.attempt,
                ]);
                (install, plan.context_source.as_deref())
            }
            None if self.version == 3 => return Err("DOCKER_PLAN_INSTALL_PROTOCOL_REQUIRED"),
            None => ("/home/agent/.reverie/docker-worker-identity".into(), None),
        };
        command.extend(["--home-dev", &self.home.dev, "--home-ino", &self.home.ino]);
        Ok(Installer {
            identity_file,
            command,
            context,
        })
    }

    fn plan_identity(&self, plan: &Plan) -> Result<String> {
        if self.version != 3
            || plan.attempt != self.operation_id
            || self.account_projection.as_deref() != Some(&plan.projection_digest)
            || hex32(&plan.payload_digest).is_none()
            || plan
                .context_source
                .as_deref()
                .is_some_and(|path| !context_source(path))
        {
            return Err(SCOPE);
        }
        let container = self.container_id.as_deref().ok_or(SCOPE)?;
        placement::identity_file(&self.operation_id, &plan.projection_digest, container)
            .ok_or(SCOPE)
    }
}

fn inherited(config: &Value) -> Result<Vec<String>> {
    if let Some(volumes) = config.get("Volumes").filter(|value| !value.is_null()) {
        let volumes = volumes.as_object().ok_or(IMAGE)?;
        if !volumes.is_empty() {
            return Err("DOCKER_IDENTITY_IMAGE_IMPLICIT_STORAGE_UNSUPPORTED");
        }
    }
    match config.get("Env") {
        Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(env)) if env.len() <= 256 => env
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .filter(|entry| entry.encode_utf16().count() <= 16384)
                    .map(str::to_owned)
                    .ok_or(ENV)
            })
            .collect(),
        _ => Err(ENV),
    }
}

fn merged_environment(
    inherited: Vec<String>,
    session: &str,
    identity: &str,
) -> Result<Vec<String>> {
    let fixed = [
        ("HOME", format!("HOME={HOME}")),
        (
            "REVERIE_SESSION_ID",
            format!("REVERIE_SESSION_ID={session}"),
        ),
        (
            "REVERIE_WORKER_IDENTITY_FILE",
            format!("REVERIE_WORKER_IDENTITY_FILE={identity}"),
        ),
    ];
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(inherited.len() + fixed.len());
    for entry in &inherited {
        let key = entry.split_once('=').map_or(entry.as_str(), |(key, _)| key);
        if key.is_empty() || !seen.insert(key) {
            return Err(ENV);
        }
        let value = fixed
            .iter()
            .find(|(name, _)| *name == key)
            .map_or(entry, |(_, fixed)| fixed);
        result.push(value.clone());
    }
    result.extend(
        fixed
            .into_iter()
            .filter(|(key, _)| !seen.contains(key))
            .map(|(_, value)| value),
    );
    Ok(result)
}

fn document(
    selection: &Selection,
    command: &[&str],
    environment: &[String],
    mounts: Vec<Value>,
) -> Value {
    let mut data = json!({
        "Image": selection.image_id,
        "User": selection.home.user,
        "Entrypoint": ["/opt/reverie-worker-client/bin/reverie"],
        "Cmd": command,
        "Env": environment,
        "OpenStdin": true,
        "StdinOnce": true,
        "AttachStdin": true,
        "AttachStdout": true,
        "AttachStderr": true,
        "Tty": false,
        "Labels": {
            "reverie.box.identity.operation": selection.operation_id,
            "reverie.box.identity.box": selection.box_id,
            "reverie.box.identity.employee": selection.employee_id,
        },
        "HostConfig": host_policy(),
    });
    data["HostConfig"]["RestartPolicy"] = json!({ "Name": "no" });
    data["HostConfig"]["Mounts"] = Value::Array(mounts);
    if selection.plan.is_some() {
        data["WorkingDir"] = json!("/");
        data["Healthcheck"] = json!({ "Test": ["NONE"] });
        let mut plan = plan_modes();
        data["HostConfig"]
            .as_object_mut()
            .expect("fixed host configuration")
            .append(&mut plan);
    }
    data
}

pub(super) fn host_policy() -> Value {
    json!({
        "Privileged": false,
        "ReadonlyRootfs": true,
        "CapDrop": ["ALL"],
        "SecurityOpt": ["no-new-privileges"],
        "NetworkMode": "none",
        "Memory": 256 * 1024 * 1024,
        "MemorySwap": 256 * 1024 * 1024,
        "PidsLimit": 32,
    })
}

pub(super) fn plan_modes() -> serde_json::Map<String, Value> {
    serde_json::Map::from_iter([
        ("AutoRemove".into(), json!(false)),
        ("PidMode".into(), json!("")),
        ("IpcMode".into(), json!("private")),
        ("UTSMode".into(), json!("")),
        ("UsernsMode".into(), json!("")),
    ])
}
