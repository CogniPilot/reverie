//! Re-observe retained HOME and Nix custody without granting another START.
mod inspection;

pub use inspection::{HolderScope, configuration, inspect};
use reverie_contracts::boxed_storage::{Purpose, Storage};
use reverie_core::ids::ContainerId;
use serde::Deserialize;
use serde_json::Value;
use std::future::Future;

const RETRY_DELAYS: [u32; 2] = [150, 600];
const REPLACED: &str = "DOCKER_STORAGE_HOLDER_REPLACED";
const ORIGINAL: &str = "DOCKER_STORAGE_ORIGINAL_HEADER_UNKNOWN";
const UNCONFIRMED: &str = "DOCKER_STORAGE_HOLDER_UNCONFIRMED";

pub struct RecordedInit {
    pub pid: u32,
    pub birth: String,
}

pub struct HeldStorage {
    pub pid: u32,
    pub value: Storage,
}

pub enum Effect {
    Inspect(Vec<String>),
    Logs(Vec<String>),
    Status {
        arguments: Vec<String>,
        attempt: u32,
        limit: u32,
    },
    Wait(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecFailure {
    TimedOut,
    Killed,
    OutOfMemory,
    TaskLimit,
    ExecRefused,
    NotRunning,
    Absent,
    EngineUnreachable,
    HelperRefused,
    Failed,
}

pub enum Evidence {
    Output(String),
    StatusFailure {
        kind: ExecFailure,
        helper: Option<String>,
    },
    Waited,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReadFailure<E> {
    Conflict(&'static str),
    Status,
    Effect(E),
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct State {
    running: bool,
    pid: u32,
}

pub async fn read<E, F>(
    id: &ContainerId,
    configuration: &Value,
    recorded: Option<&RecordedInit>,
    mut effect: impl FnMut(Effect) -> F,
) -> Result<Option<HeldStorage>, ReadFailure<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    let state = state(id, configuration, &mut effect).await?;
    if !state.running {
        return Ok(None);
    }
    if state.pid == 0 {
        return Err(ReadFailure::Conflict(inspection::CHANGED));
    }
    let header = output(effect(Effect::Logs(vec!["logs".into(), id.as_str().into()])).await)?;
    let first =
        Storage::read(&header, Purpose::Observation).ok_or(ReadFailure::Conflict(ORIGINAL))?;
    let birth = first
        .holder_birth()
        .ok_or(ReadFailure::Conflict(ORIGINAL))?;
    let Some(status) = status(id, birth, configuration, &mut effect).await? else {
        return Ok(None);
    };
    let value =
        Storage::read(&status, Purpose::Observation).ok_or(ReadFailure::Conflict(REPLACED))?;
    if value != first || recorded.is_some_and(|init| init.pid != state.pid || init.birth != birth) {
        return Err(ReadFailure::Conflict(REPLACED));
    }
    Ok(Some(HeldStorage {
        pid: state.pid,
        value,
    }))
}

async fn state<E, F>(
    id: &ContainerId,
    configuration: &Value,
    effect: &mut impl FnMut(Effect) -> F,
) -> Result<State, ReadFailure<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    let arguments = ["container", "inspect", id.as_str()]
        .map(str::to_owned)
        .to_vec();
    let wire = output(effect(Effect::Inspect(arguments)).await)?;
    let mut raw = inspect(&wire, id, configuration).map_err(ReadFailure::Conflict)?;
    serde_json::from_value(raw["State"].take())
        .map_err(|_| ReadFailure::Conflict(inspection::CHANGED))
}

async fn status<E, F>(
    id: &ContainerId,
    birth: &str,
    configuration: &Value,
    effect: &mut impl FnMut(Effect) -> F,
) -> Result<Option<String>, ReadFailure<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    let arguments = [
        "exec",
        id.as_str(),
        "/bin/reverie-docker-resources",
        "storage-status",
        "--holder-start",
        birth,
    ]
    .map(str::to_owned)
    .to_vec();
    let limit = u32::try_from(RETRY_DELAYS.len() + 1).expect("bounded storage read retries");
    for (attempt, delay) in [0].into_iter().chain(RETRY_DELAYS).enumerate() {
        if delay != 0
            && !matches!(
                effect(Effect::Wait(delay))
                    .await
                    .map_err(ReadFailure::Effect)?,
                Evidence::Waited
            )
        {
            return Err(ReadFailure::Conflict(UNCONFIRMED));
        }
        let attempt = u32::try_from(attempt + 1).expect("bounded storage read retries");
        match effect(Effect::Status {
            arguments: arguments.clone(),
            attempt,
            limit,
        })
        .await
        .map_err(ReadFailure::Effect)?
        {
            Evidence::Output(wire) => return Ok(Some(wire)),
            Evidence::StatusFailure { kind, helper } => {
                match status_action(kind, helper.as_deref()) {
                    StatusAction::Inspect if !state(id, configuration, effect).await?.running => {
                        return Ok(None);
                    }
                    StatusAction::Inspect | StatusAction::Retry => (),
                    StatusAction::Replaced => return Err(ReadFailure::Conflict(REPLACED)),
                    StatusAction::Fail => break,
                }
            }
            Evidence::Waited => return Err(ReadFailure::Conflict(UNCONFIRMED)),
        }
    }
    Err(ReadFailure::Status)
}

enum StatusAction {
    Retry,
    Inspect,
    Replaced,
    Fail,
}

fn status_action(kind: ExecFailure, helper: Option<&str>) -> StatusAction {
    if helper == Some("BOXED_STORAGE_HOLDER_CHANGED") {
        return StatusAction::Replaced;
    }
    match kind {
        ExecFailure::NotRunning | ExecFailure::Absent => StatusAction::Inspect,
        ExecFailure::TimedOut | ExecFailure::EngineUnreachable => StatusAction::Fail,
        _ => StatusAction::Retry,
    }
}

fn output<E>(reply: Result<Evidence, E>) -> Result<String, ReadFailure<E>> {
    match reply.map_err(ReadFailure::Effect)? {
        Evidence::Output(text) => Ok(text),
        _ => Err(ReadFailure::Conflict(UNCONFIRMED)),
    }
}

#[cfg(test)]
mod tests;
