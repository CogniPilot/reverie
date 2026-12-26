//! Observe the same boxed source on both sides of the provider read.
mod engine;
mod local_viewer;
mod protected;
#[cfg(test)]
use engine::Scope;
pub use engine::{CommandRead, EngineSource, EngineSourceError};
pub(crate) use engine::{INIT_LABEL, native_init_arguments};
pub use local_viewer::local_viewer_exited;
pub use protected::{ProofCheck, ProtectedObservation, SourceCapture, proof_check};

use reverie_contracts::{
    boxed_provider::PlanActivity,
    docker_worker_selection::{digest, plan_source_start_ticks},
};
use reverie_core::plan_move::source::Init;
use reverie_worker_client_manifest::Readback as WorkerClientReadback;
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    Inspect,
    WorkerClient,
    Init,
    Provider,
}

pub enum Readback {
    Inspection(String),
    Text(String),
    PlanActivity(LiveActivity),
    ProviderUnavailable,
}

pub struct LiveActivity {
    pub pane: String,
    pub activity: PlanActivity,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Observation {
    Running { init: Init, provider: Provider },
    Stopped { terminal_state_digest: String },
    ProviderUnavailable,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Provider {
    Observed {
        view_digest: String,
        #[serde(skip)]
        activity: Option<PlanActivity>,
    },
    Unobserved,
}

impl Provider {
    pub fn confirmed_idle(&self) -> bool {
        matches!(
            self,
            Self::Observed {
                activity: Some(PlanActivity::Idle),
                ..
            }
        )
    }
}

#[derive(Debug)]
pub enum Failure<E> {
    Refused,
    Client(reverie_worker_client_manifest::Error),
    Effect(E),
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct State {
    running: bool,
    paused: bool,
    restarting: bool,
    dead: bool,
    pid: u32,
    status: String,
}

impl State {
    fn parse<E>(wire: &str) -> Result<Self, Failure<E>> {
        let state: Self = serde_json::from_str(wire).map_err(|_| Failure::Refused)?;
        if state.paused || state.restarting || state.dead || !state.admitted_pid() {
            return Err(Failure::Refused);
        }
        if !(1..=40).contains(&state.status.encode_utf16().count()) {
            return Err(Failure::Refused);
        }
        Ok(state)
    }

    fn admitted_pid(&self) -> bool {
        if self.running {
            (1..=i32::MAX as u32).contains(&self.pid)
        } else {
            self.pid == 0 && matches!(self.status.as_str(), "created" | "exited")
        }
    }
}

pub async fn capture<E, F>(
    force: bool,
    manifest: &str,
    mut effect: impl FnMut(Effect) -> F,
) -> Result<Observation, Failure<E>>
where
    F: Future<Output = Result<Readback, E>>,
{
    let first = inspection(effect(Effect::Inspect).await)?;
    let state = State::parse(&first)?;
    if state.running {
        observe_running(force, state.pid, manifest, effect).await
    } else {
        let last = inspection(effect(Effect::Inspect).await)?;
        State::parse(&last)?;
        let original = digest(&first).map_err(|_| Failure::Refused)?;
        let terminal = digest(&last).map_err(|_| Failure::Refused)?;
        if !force || original != terminal {
            return Err(Failure::Refused);
        }
        Ok(Observation::Stopped {
            terminal_state_digest: terminal,
        })
    }
}

async fn observe_running<E, F>(
    force: bool,
    pid: u32,
    manifest: &str,
    mut effect: impl FnMut(Effect) -> F,
) -> Result<Observation, Failure<E>>
where
    F: Future<Output = Result<Readback, E>>,
{
    WorkerClientReadback::installed(&required(effect(Effect::WorkerClient).await)?, manifest)
        .map_err(Failure::Client)?;
    let before = init(effect(Effect::Init).await)?;
    let provider = match effect(Effect::Provider).await.map_err(Failure::Effect)? {
        Readback::Text(descriptor) => Provider::Observed {
            view_digest: digest(&descriptor).map_err(|_| Failure::Refused)?,
            activity: None,
        },
        Readback::PlanActivity(report) => Provider::Observed {
            view_digest: digest(&report.pane).map_err(|_| Failure::Refused)?,
            activity: Some(report.activity),
        },
        Readback::ProviderUnavailable if force => Provider::Unobserved,
        Readback::ProviderUnavailable => return Ok(Observation::ProviderUnavailable),
        Readback::Inspection(_) => return Err(Failure::Refused),
    };
    let after = inspection(effect(Effect::Inspect).await)?;
    let after = State::parse(&after)?;
    let last = init(effect(Effect::Init).await)?;
    if !after.running || after.pid != pid || before != last {
        return Err(Failure::Refused);
    }
    Ok(Observation::Running {
        init: Init {
            pid,
            start_ticks: last,
        },
        provider,
    })
}

fn inspection<E>(reply: Result<Readback, E>) -> Result<String, Failure<E>> {
    match reply.map_err(Failure::Effect)? {
        Readback::Inspection(state) => Ok(state),
        _ => Err(Failure::Refused),
    }
}

fn required<E>(reply: Result<Readback, E>) -> Result<String, Failure<E>> {
    match reply.map_err(Failure::Effect)? {
        Readback::Text(text) => Ok(text),
        _ => Err(Failure::Refused),
    }
}

fn init<E>(reply: Result<Readback, E>) -> Result<String, Failure<E>> {
    plan_source_start_ticks(&required(reply)?).ok_or(Failure::Refused)
}

#[cfg(test)]
mod tests;
