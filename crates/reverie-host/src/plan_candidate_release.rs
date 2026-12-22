//! Release one journaled, unoccupied replacement from the shared laptop pool.
//! The caller retains the live move guard through each effect and publication.
use reverie_core::ids::ContainerId;
use serde::Deserialize;
use std::{collections::HashMap, future::Future};

pub struct Candidate {
    pub employee: String,
    pub candidate_employee: Option<String>,
    pub container: Option<String>,
    pub recorded_container: Option<String>,
    pub deployment: String,
    pub box_id: String,
}

impl Candidate {
    fn container(&self) -> Result<ContainerId, Outcome> {
        let container = self.container.as_deref().filter(|id| !id.is_empty());
        let Some(container) = container else {
            return Err(Outcome::None);
        };
        if self.candidate_employee.as_deref() != Some(&self.employee)
            || self.recorded_container.as_deref() == Some(container)
        {
            return Err(Outcome::Occupied);
        }
        ContainerId::parse(container).map_err(|_| Outcome::Occupied)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    None,
    Absent,
    AlreadyStopped,
    Stopped,
    Occupied,
}

impl Outcome {
    pub fn code(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Absent => "absent",
            Self::AlreadyStopped => "already-stopped",
            Self::Stopped => "stopped",
            Self::Occupied => "occupied",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    List(ContainerId),
    Inspect(ContainerId),
    Provider,
    CheckTools,
    Stop(ContainerId),
}

impl Effect {
    pub fn code(&self) -> &'static str {
        match self {
            Self::List(_) => "list",
            Self::Inspect(_) => "inspect",
            Self::Provider => "provider",
            Self::CheckTools => "check-tools",
            Self::Stop(_) => "stop",
        }
    }

    pub fn arguments(&self) -> Option<Vec<String>> {
        let args: &[&str] = match self {
            Self::List(id) => {
                return Some(vec![
                    "container".into(),
                    "ls".into(),
                    "--all".into(),
                    "--no-trunc".into(),
                    "--filter".into(),
                    format!("id={}", id.as_str()),
                    "--format".into(),
                    "{{.ID}}".into(),
                ]);
            }
            Self::Inspect(id) => &["container", "inspect", id.as_str()],
            Self::Stop(id) => &["container", "stop", "--time", "20", id.as_str()],
            Self::Provider | Self::CheckTools => return None,
        };
        Some(args.iter().map(|arg| (*arg).to_owned()).collect())
    }
}

pub enum Evidence {
    Engine(String),
    Provider { running: bool, kind: Option<String> },
    ProviderUnavailable,
    WithoutTools(bool),
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReleaseError<E> {
    Effect(E),
    Evidence,
    StillRunning,
    StopUnconfirmed,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Inspection {
    id: String,
    state: State,
    config: Option<Config>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct State {
    running: bool,
    paused: Option<bool>,
    restarting: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Config {
    labels: Option<HashMap<String, String>>,
}

impl Inspection {
    fn belongs_to(&self, id: &ContainerId, candidate: &Candidate) -> bool {
        self.id == id.as_str()
            && self.state.paused != Some(true)
            && self.state.restarting != Some(true)
            && self
                .config
                .as_ref()
                .and_then(|config| config.labels.as_ref())
                .is_some_and(|labels| {
                    [
                        ("reverie.boxed.employee", &candidate.employee),
                        ("reverie.boxed.instance", &candidate.deployment),
                        ("reverie.boxed.box", &candidate.box_id),
                    ]
                    .iter()
                    .all(|(key, expected)| labels.get(*key) == Some(*expected))
                })
    }
}

pub async fn release<E, F>(
    candidate: &Candidate,
    mut effect: impl FnMut(Effect) -> F,
) -> Result<Outcome, ReleaseError<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    let id = match candidate.container() {
        Ok(id) => id,
        Err(outcome) => return Ok(outcome),
    };
    let listing = output(effect(Effect::List(id.clone())).await)?;
    if listing.trim().is_empty() {
        return Ok(Outcome::Absent);
    }
    if listing.trim() != id.as_str() {
        return Ok(Outcome::Occupied);
    }
    let before = inspect(effect(Effect::Inspect(id.clone())).await)?;
    let Some(before) = before.filter(|row| row.belongs_to(&id, candidate)) else {
        return Ok(Outcome::Occupied);
    };
    if !before.state.running {
        return Ok(Outcome::AlreadyStopped);
    }
    if !unoccupied(&mut effect).await? {
        return Ok(Outcome::Occupied);
    }
    output(effect(Effect::Stop(id.clone())).await)?;
    let after = inspect(effect(Effect::Inspect(id.clone())).await)?;
    match after.filter(|row| row.belongs_to(&id, candidate)) {
        Some(row) if !row.state.running => Ok(Outcome::Stopped),
        Some(_) => Err(ReleaseError::StillRunning),
        None => Err(ReleaseError::StopUnconfirmed),
    }
}

fn output<E>(reply: Result<Evidence, E>) -> Result<String, ReleaseError<E>> {
    match reply.map_err(ReleaseError::Effect)? {
        Evidence::Engine(output) => Ok(output),
        _ => Err(ReleaseError::Evidence),
    }
}

fn inspect<E>(reply: Result<Evidence, E>) -> Result<Option<Inspection>, ReleaseError<E>> {
    let wire = output(reply)?;
    let rows = serde_json::from_str::<Vec<serde_json::Value>>(&wire)
        .map_err(|_| ReleaseError::Evidence)?;
    let Ok([row]) = <[_; 1]>::try_from(rows) else {
        return Ok(None);
    };
    Ok(serde_json::from_value(row).ok())
}

async fn unoccupied<E, F>(effect: &mut impl FnMut(Effect) -> F) -> Result<bool, ReleaseError<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    match effect(Effect::Provider)
        .await
        .map_err(ReleaseError::Effect)?
    {
        Evidence::Provider { running, kind } => {
            Ok(running && matches!(kind.as_deref(), Some("absent" | "exited")))
        }
        Evidence::ProviderUnavailable => match effect(Effect::CheckTools)
            .await
            .map_err(ReleaseError::Effect)?
        {
            Evidence::WithoutTools(missing) => Ok(missing),
            _ => Err(ReleaseError::Evidence),
        },
        _ => Err(ReleaseError::Evidence),
    }
}

#[cfg(test)]
mod tests;
