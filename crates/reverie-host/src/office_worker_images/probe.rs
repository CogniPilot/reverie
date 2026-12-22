//! Qualify the tools in an immutable laptop image through one disposable probe.
//! The caller supplies its authority at dispatch. Cleanup only receives the
//! immutable ID earned by this probe's successful create.
mod report;

use super::MAX_BYTES;
pub use report::{Outcome, classify};
use reverie_contracts::{boxed_provider::PROGRAM, worker_image_switch::WorkerImageId};
use reverie_core::ids::ContainerId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, future::Future};

const PURPOSE: &str = "boxed-worker-tools-probe-v1";
const PURPOSE_LABEL: &str = "org.reverie.purpose";
const FIXED: &str = "Fixed laptop image required";
const UNCONFIRMED: &str = "the container engine could not run the check";
const TIMEOUT_MS: u64 = 30_000;
const POLL_MS: u64 = 500;
const PROBE_SESSION: &str = "00000000-0000-4000-8000-000000000001";
const PROBE_OPERATION: &str = "00000000-0000-4000-8000-000000000002";
const TMUX: &str = "/opt/reverie-worker-tools/bin/tmux";

#[derive(Deserialize)]
pub struct LegacyPrograms {
    probe: String,
    presence: String,
}

pub struct Probe {
    image: WorkerImageId,
    name: String,
    legacy: Option<LegacyPrograms>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Effect {
    Docker {
        arguments: Vec<String>,
        cleanup: bool,
    },
    Create {
        name: String,
        configuration: Value,
    },
    Clock,
    Delay {
        ms: u64,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Reply {
    Text { text: String },
    Time { ms: u64 },
    Done,
    Unavailable,
    Revoked,
}

#[derive(Debug)]
pub enum Failure<E> {
    Revoked,
    Bridge(E),
}

enum Refusal<E> {
    Uncertain(&'static str),
    Failure(Failure<E>),
}

type Res<T, E> = Result<T, Refusal<E>>;

impl Probe {
    pub fn new(image: &str, legacy: Option<LegacyPrograms>) -> Result<Self, &'static str> {
        let image = WorkerImageId::parse(image).map_err(|_| FIXED)?;
        if legacy.as_ref().is_some_and(|legacy| {
            legacy.probe.is_empty()
                || legacy.presence.is_empty()
                || legacy.probe.len().saturating_add(legacy.presence.len()) > MAX_BYTES / 2
        }) {
            return Err("Invalid legacy laptop probe program");
        }
        let name = format!("reverie-boxed-tools-probe-{}", &image.as_str()[7..39]);
        Ok(Self {
            image,
            name,
            legacy,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn configuration(&self) -> Value {
        let (entry, args): (&str, Vec<&str>) = match &self.legacy {
            None => (PROGRAM, vec!["probe-provider-tools"]),
            Some(legacy) => (
                "/opt/reverie-worker-client/bin/node",
                vec![
                    "--input-type=commonjs",
                    "-e",
                    &legacy.probe,
                    "--",
                    &legacy.presence,
                    TMUX,
                    PROBE_SESSION,
                    PROBE_OPERATION,
                ],
            ),
        };
        json!({
            "Image":self.image.as_str(),
            "Entrypoint":[entry], "Cmd":args,
            "Env":["HOME=/tmp", "TMPDIR=/tmp", "TMUX_TMPDIR=/tmp"],
            "WorkingDir":"/",
            "Labels":{(PURPOSE_LABEL):PURPOSE},
            "NetworkDisabled":true,
            "HostConfig":{
                "ReadonlyRootfs":true, "CapDrop":["ALL"], "SecurityOpt":["no-new-privileges"],
                "NetworkMode":"none", "Memory":268435456, "MemorySwap":268435456,
                "PidsLimit":64, "NanoCpus":1000000000, "RestartPolicy":{"Name":"no"},
                "Tmpfs":{"/tmp":"rw,nosuid,nodev,size=16777216,mode=1777"}
            }
        })
    }

    pub async fn run<E, F>(&self, apply: impl Fn(Effect) -> F) -> Result<Outcome, Failure<E>>
    where
        F: Future<Output = Result<Reply, E>>,
    {
        match self.run_inner(&apply).await {
            Ok(outcome) => Ok(outcome),
            Err(Refusal::Uncertain(why)) => Ok(Outcome::Unknown { why }),
            Err(Refusal::Failure(error)) => Err(error),
        }
    }

    async fn run_inner<E, F>(&self, apply: &impl Fn(Effect) -> F) -> Res<Outcome, E>
    where
        F: Future<Output = Result<Reply, E>>,
    {
        self.settle_earlier(apply).await?;
        let created = Effect::Create {
            name: self.name.clone(),
            configuration: self.configuration(),
        };
        let id = text(read(apply, created).await?)?;
        let id = ContainerId::parse(&id).map_err(|_| Refusal::Uncertain(UNCONFIRMED))?;
        let outcome = self.inspect_tools(apply, &id).await;
        cleanup(apply, &id).await;
        outcome
    }

    async fn settle_earlier<E, F>(&self, apply: &impl Fn(Effect) -> F) -> Res<(), E>
    where
        F: Future<Output = Result<Reply, E>>,
    {
        let filter = format!("name=^/{}$", self.name);
        let listed = docker(
            apply,
            [
                "ls",
                "--all",
                "--no-trunc",
                "--filter",
                &filter,
                "--format",
                "{{.ID}}",
            ],
            false,
        )
        .await?;
        let mut ids = listed.split('\n').filter(|id| !id.is_empty());
        let Some(id) = ids.next() else { return Ok(()) };
        let invalid = || {
            Refusal::Uncertain(
                "an earlier check of it left a container the office cannot account for",
            )
        };
        let id = ContainerId::parse(id).map_err(|_| invalid())?;
        if ids.next().is_some() {
            return Err(invalid());
        }
        let state = self.state(apply, &id).await?;
        if state.running || state.status == "running" {
            return Err(Refusal::Uncertain(
                "an earlier check of it is still running",
            ));
        }
        docker(apply, ["rm", id.as_str()], false).await.map(|_| ())
    }

    async fn state<E, F>(&self, apply: &impl Fn(Effect) -> F, id: &ContainerId) -> Res<State, E>
    where
        F: Future<Output = Result<Reply, E>>,
    {
        let wire = docker(apply, ["inspect", id.as_str()], false).await?;
        let [found]: [Inspection; 1] = decode(&wire).ok_or(Refusal::Uncertain(UNCONFIRMED))?;
        if found.id != id.as_str()
            || found.name.strip_prefix('/') != Some(self.name())
            || found.image != self.image.as_str()
            || found
                .config
                .labels
                .get(PURPOSE_LABEL)
                .is_none_or(|purpose| purpose != PURPOSE)
        {
            return Err(Refusal::Uncertain(UNCONFIRMED));
        }
        Ok(found.state)
    }

    async fn inspect_tools<E, F>(
        &self,
        apply: &impl Fn(Effect) -> F,
        id: &ContainerId,
    ) -> Res<Outcome, E>
    where
        F: Future<Output = Result<Reply, E>>,
    {
        docker(apply, ["start", id.as_str()], false).await?;
        let start = time(apply).await?;
        let mut state = self.state(apply, id).await?;
        for _ in 0..(TIMEOUT_MS / POLL_MS) {
            if !state.in_flight() {
                return probe_logs(apply, id, state).await;
            }
            if time(apply).await?.saturating_sub(start) >= TIMEOUT_MS {
                break;
            }
            match read(apply, Effect::Delay { ms: POLL_MS }).await? {
                Reply::Done => state = self.state(apply, id).await?,
                _ => return Err(Refusal::Uncertain(UNCONFIRMED)),
            }
        }
        if !state.in_flight() {
            return probe_logs(apply, id, state).await;
        }
        Err(Refusal::Uncertain("the check did not finish in time"))
    }
}

async fn probe_logs<E, F>(
    apply: &impl Fn(Effect) -> F,
    id: &ContainerId,
    state: State,
) -> Res<Outcome, E>
where
    F: Future<Output = Result<Reply, E>>,
{
    if state.status != "exited" {
        return Err(Refusal::Uncertain("the check did not finish"));
    }
    Ok(classify(
        &docker(apply, ["logs", id.as_str()], false).await?,
    ))
}

async fn cleanup<E, F>(apply: &impl Fn(Effect) -> F, id: &ContainerId)
where
    F: Future<Output = Result<Reply, E>>,
{
    if docker(apply, ["rm", id.as_str()], true).await.is_err() {
        let _ = docker(apply, ["stop", "--time", "2", id.as_str()], true).await;
        let _ = docker(apply, ["rm", id.as_str()], true).await;
    }
}

async fn docker<E, F, const N: usize>(
    apply: &impl Fn(Effect) -> F,
    arguments: [&str; N],
    cleanup: bool,
) -> Res<String, E>
where
    F: Future<Output = Result<Reply, E>>,
{
    let arguments = std::iter::once("container")
        .chain(arguments)
        .map(str::to_owned)
        .collect();
    text(read(apply, Effect::Docker { arguments, cleanup }).await?)
}

async fn read<E, F>(apply: &impl Fn(Effect) -> F, effect: Effect) -> Res<Reply, E>
where
    F: Future<Output = Result<Reply, E>>,
{
    match apply(effect).await {
        Ok(Reply::Revoked) => Err(Refusal::Failure(Failure::Revoked)),
        Ok(Reply::Unavailable) => Err(Refusal::Uncertain(UNCONFIRMED)),
        Ok(reply) => Ok(reply),
        Err(error) => Err(Refusal::Failure(Failure::Bridge(error))),
    }
}

async fn time<E, F>(apply: &impl Fn(Effect) -> F) -> Res<u64, E>
where
    F: Future<Output = Result<Reply, E>>,
{
    match read(apply, Effect::Clock).await? {
        Reply::Time { ms } => Ok(ms),
        _ => Err(Refusal::Uncertain(UNCONFIRMED)),
    }
}

fn text<E>(reply: Reply) -> Res<String, E> {
    match reply {
        Reply::Text { text } if text.len() <= MAX_BYTES => Ok(text),
        _ => Err(Refusal::Uncertain(UNCONFIRMED)),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Inspection {
    id: String,
    name: String,
    image: String,
    config: Config,
    state: State,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Config {
    labels: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct State {
    running: bool,
    status: String,
}

impl State {
    fn in_flight(&self) -> bool {
        self.running || matches!(self.status.as_str(), "running" | "created")
    }
}

fn decode<T: serde::de::DeserializeOwned>(wire: &str) -> Option<T> {
    (wire.len() <= MAX_BYTES)
        .then(|| serde_json::from_str(wire).ok())
        .flatten()
}

#[cfg(test)]
mod tests;
