//! Fixed Docker commands and inspection admission for one original source.
use super::{Effect, Failure, LiveActivity, Observation, Readback, capture};
use reverie_contracts::{
    boxed_provider::{ENVIRONMENT, PROGRAM},
    boxed_worker_fingerprint::{self, Subject},
    docker_worker_selection::PlanSource,
    js_json::{self, Value},
    worker_image_switch::WorkerImageId,
};
use reverie_core::ids::{ContainerId, NativeOperationId, ProfileSessionId};
use reverie_worker_client_manifest::{ENTRY, valid_digest};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{collections::HashMap, future::Future, path::Path};

pub(crate) const INIT_LABEL: &str = "org.reverie.worker-plan-init-probe";
const CLIENT_LABEL: &str = "org.reverie.worker-client.manifest";
const INSPECT_LIMIT: usize = 1024 * 1024;
const CLEARED_INIT_ENV: &[&str] = &[
    "NODE_V8_COVERAGE",
    "NODE_COMPILE_CACHE",
    "NODE_REPL_EXTERNAL_MODULE",
    "NODE_EXTRA_CA_CERTS",
    "LD_DEBUG",
    "LD_DEBUG_OUTPUT",
    "LD_PROFILE",
    "LD_TRACE_LOADED_OBJECTS",
    "LD_SHOW_AUXV",
    "LD_WARN",
    "LD_VERBOSE",
    "MALLOC_TRACE",
];

pub(crate) fn native_init_arguments(container: &ContainerId) -> Vec<String> {
    let mut arguments = vec!["exec"];
    arguments.extend(ENVIRONMENT.iter().flat_map(|value| ["--env", value]));
    arguments.extend(CLEARED_INIT_ENV.iter().flat_map(|name| ["--env", name]));
    arguments.extend([container.as_str(), PROGRAM, "observe-init"]);
    arguments.into_iter().map(str::to_owned).collect()
}

pub(super) struct Scope {
    pub container: String,
    pub image: String,
    pub operation: String,
    pub employee: String,
    pub session: String,
    pub generation: String,
    pub deployment: String,
    pub box_id: String,
    pub manifest: String,
}

pub struct EngineSource {
    container: ContainerId,
    image: WorkerImageId,
    operation: NativeOperationId,
    session: ProfileSessionId,
    scope: Scope,
    expected: Value,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandRead {
    Image,
    Inspect,
    WorkerClient,
    NativeInit,
    Provider,
}

#[derive(Debug)]
pub enum EngineSourceError<E> {
    Inspection,
    UnsupportedProbe,
    Read(E),
}

impl EngineSource {
    pub fn published(original: &PlanSource, deployment: &str, box_id: &str) -> Option<Self> {
        let original = original.scope();
        if original.deployment != deployment {
            return None;
        }
        Self::new(
            Scope {
                container: original.container.clone(),
                image: original.image.clone(),
                operation: original.operation.clone(),
                employee: original.employee.clone(),
                session: original.session.clone(),
                generation: original.generation.to_string(),
                deployment: original.deployment.clone(),
                box_id: box_id.to_owned(),
                manifest: original.manifest.clone(),
            },
            &original.retained,
        )
    }

    /// Construct a read target from an already selected and bound continuation.
    pub(super) fn new(scope: Scope, retained: &str) -> Option<Self> {
        if !valid_digest(&scope.manifest) || !valid_digest(&scope.box_id) {
            return None;
        }
        let expected = js_json::parse_unique(retained, 128).ok()?;
        if !matches!(expected, Value::Object(_)) {
            return None;
        }
        Some(Self {
            container: ContainerId::parse(&scope.container).ok()?,
            image: WorkerImageId::parse(&scope.image).ok()?,
            operation: NativeOperationId::parse(&scope.operation).ok()?,
            session: ProfileSessionId::parse(&scope.session).ok()?,
            scope,
            expected,
        })
    }

    /// Confirm the installed image before observing a retained source.
    pub async fn preview<E, F, P>(
        &self,
        read: impl Fn(CommandRead, Vec<String>) -> F,
        activity: impl Fn() -> P,
    ) -> Result<Observation, Failure<EngineSourceError<E>>>
    where
        F: Future<Output = Result<Option<String>, E>>,
        P: Future<Output = Result<Option<LiveActivity>, E>>,
    {
        let image = read(CommandRead::Image, self.arguments(CommandRead::Image))
            .await
            .map_err(|error| Failure::Effect(EngineSourceError::Read(error)))?;
        self.verify_image(image.as_deref().ok_or(Failure::Refused)?)
            .ok_or(Failure::Refused)?;
        let (read, activity) = (&read, &activity);
        capture(true, &self.scope.manifest, |effect| async move {
            if effect == Effect::Provider {
                let result = activity().await.map_err(EngineSourceError::Read)?;
                return Ok(result.map_or(Readback::ProviderUnavailable, Readback::PlanActivity));
            }
            self.read(read, effect).await
        })
        .await
    }

    /// Admit the actual Engine inspection against the retained configuration
    /// before issuing any guest command.
    pub async fn observe<E, F>(
        &self,
        force: bool,
        read: impl Fn(CommandRead, Vec<String>) -> F,
    ) -> Result<Observation, Failure<EngineSourceError<E>>>
    where
        F: Future<Output = Result<Option<String>, E>>,
    {
        capture(force, &self.scope.manifest, |effect| {
            self.read(&read, effect)
        })
        .await
    }

    async fn read<E, F>(
        &self,
        read: &impl Fn(CommandRead, Vec<String>) -> F,
        effect: Effect,
    ) -> Result<Readback, EngineSourceError<E>>
    where
        F: Future<Output = Result<Option<String>, E>>,
    {
        let command = CommandRead::from(effect);
        match read(command, self.arguments(command))
            .await
            .map_err(EngineSourceError::Read)?
        {
            Some(wire) if command == CommandRead::Inspect => self.inspect(&wire),
            Some(wire) => Ok(Readback::Text(wire)),
            None if command == CommandRead::Provider => Ok(Readback::ProviderUnavailable),
            None => Err(EngineSourceError::Inspection),
        }
    }

    fn arguments(&self, command: CommandRead) -> Vec<String> {
        let cid = self.container.as_str();
        let arguments = match command {
            CommandRead::Image => vec!["image", "inspect", self.image.as_str()],
            CommandRead::Inspect => vec!["container", "inspect", cid],
            CommandRead::WorkerClient => vec![
                "exec",
                cid,
                ENTRY,
                "worker-client",
                "status",
                "--expected-digest",
                &self.scope.manifest,
            ],
            CommandRead::NativeInit => return native_init_arguments(&self.container),
            CommandRead::Provider => Vec::new(),
        };
        arguments.into_iter().map(str::to_owned).collect()
    }

    fn verify_image(&self, wire: &str) -> Option<()> {
        if wire.len() > INSPECT_LIMIT {
            return None;
        }
        let [image]: [Image<'_>; 1] = serde_json::from_str(wire).ok()?;
        (image.id == self.image.as_str()
            && image.config.labels.get(CLIENT_LABEL) == Some(&self.scope.manifest))
        .then_some(())
    }

    fn inspect<E>(&self, wire: &str) -> Result<Readback, EngineSourceError<E>> {
        let refused = EngineSourceError::Inspection;
        if wire.len() > INSPECT_LIMIT {
            return Err(refused);
        }
        let [raw]: [&RawValue; 1] =
            serde_json::from_str(wire).map_err(|_| EngineSourceError::Inspection)?;
        let row: Inspection<'_> =
            serde_json::from_str(raw.get()).map_err(|_| EngineSourceError::Inspection)?;
        if row.id != self.container.as_str()
            || row.image != self.image.as_str()
            || !self.matches_labels(&row.config.labels)
            || !row.safe()
        {
            return Err(refused);
        }
        self.verify_fingerprint(raw.get())
            .map_err(|_| EngineSourceError::Inspection)?;
        if row
            .config
            .labels
            .get(INIT_LABEL)
            .is_none_or(|value| value != "v1")
        {
            return Err(EngineSourceError::UnsupportedProbe);
        }
        Ok(Readback::Inspection(row.state.get().to_owned()))
    }

    fn verify_fingerprint(&self, wire: &str) -> Result<(), ()> {
        let row = boxed_worker_fingerprint::Inspection::read(wire).map_err(|_| ())?;
        let subject = Subject {
            employee: &self.scope.employee,
            session: self.session.as_str(),
            deployment: &self.scope.deployment,
            boxed: true,
        };
        row.matching(&subject, &self.expected)
            .map_err(|_| ())?
            .map(|_| ())
            .ok_or(())
    }

    fn matches_labels(&self, labels: &HashMap<String, String>) -> bool {
        [
            ("reverie.boxed.instance", self.scope.deployment.as_str()),
            ("reverie.boxed.box", &self.scope.box_id),
            ("reverie.boxed.employee", &self.scope.employee),
            ("reverie.boxed.session", self.session.as_str()),
            ("reverie.boxed.operation", self.operation.as_str()),
            ("reverie.boxed.generation", &self.scope.generation),
            (CLIENT_LABEL, &self.scope.manifest),
        ]
        .iter()
        .all(|(key, expected)| labels.get(*key).is_some_and(|value| value == expected))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Image<'a> {
    id: &'a str,
    config: ImageConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ImageConfig {
    labels: HashMap<String, String>,
}

impl From<Effect> for CommandRead {
    fn from(effect: Effect) -> Self {
        match effect {
            Effect::Inspect => Self::Inspect,
            Effect::WorkerClient => Self::WorkerClient,
            Effect::Init => Self::NativeInit,
            Effect::Provider => Self::Provider,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Inspection<'a> {
    id: &'a str,
    image: &'a str,
    config: Config<'a>,
    host_config: HostConfig,
    mounts: Vec<Mount>,
    state: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Config<'a> {
    user: &'a str,
    labels: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct HostConfig {
    privileged: bool,
    auto_remove: bool,
    restart_policy: Restart,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Restart {
    name: String,
    maximum_retry_count: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Mount {
    destination: String,
}

impl Inspection<'_> {
    fn safe(&self) -> bool {
        let host = &self.host_config;
        !host.privileged
            && !host.auto_remove
            && host.restart_policy.name == "no"
            && host.restart_policy.maximum_retry_count == 0
            && nonroot_user(self.config.user)
            && self.mounts.len() <= 128
            && self
                .mounts
                .iter()
                .all(|mount| safe_destination(&mount.destination))
    }
}

fn nonroot_user(user: &str) -> bool {
    let numeric =
        |id: &str| (1..=10).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit());
    let (uid, gid) = user
        .split_once(':')
        .map_or((user, None), |(uid, gid)| (uid, Some(gid)));
    numeric(uid) && uid.bytes().any(|byte| byte != b'0') && gid.is_none_or(numeric)
}

fn safe_destination(destination: &str) -> bool {
    if !destination.starts_with('/')
        || destination.contains(['\r', '\n', '\0'])
        || destination.split('/').any(|part| part == "..")
        || matches!(destination, "/var/run/docker.sock" | "/run/docker.sock")
        || destination.starts_with("/run/reverie-engine")
    {
        return false;
    }
    let actual = Path::new(destination);
    ![
        "/opt/reverie-worker-client",
        "/opt/reverie-worker-tools",
        "/proc",
    ]
    .into_iter()
    .any(|path| actual.starts_with(path) || Path::new(path).starts_with(actual))
}
