//! Bind every stop read to the source in the durable cursor.
use super::{Evidence, JournalEffect, StopFailure, stop_journal};
use crate::plan_source_observation::{
    CommandRead, EngineSourceError, Failure, Observation, SourceCapture,
};
use reverie_contracts::plan_move_transition::{CursorPublication, OriginalStop};
use std::{
    future::Future,
    sync::{Mutex, OnceLock},
    time::Instant,
};

const UNCONFIRMED: &str = "DOCKER_PLAN_SOURCE_UNCONFIRMED";

pub enum InstalledEffect {
    QualifyImage,
    Read {
        command: CommandRead,
        arguments: Vec<String>,
    },
    RetainStorage,
    Publish {
        change: CursorPublication,
        deadline: f64,
    },
    Stop {
        arguments: Vec<String>,
        deadline: f64,
    },
}

pub enum InstalledReply {
    Read(Option<String>),
    Acknowledged,
}

#[derive(Debug)]
pub enum InstalledFailure<E> {
    Client(reverie_worker_client_manifest::Error),
    Effect(E),
    Refused(&'static str),
}

struct Installed<P> {
    source: SourceCapture,
    deadline: Mutex<Option<f64>>,
    effect: P,
}

fn millis() -> f64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// Recheck on the installed caller's event loop immediately before dispatch.
pub fn observation_current(deadline: f64) -> bool {
    deadline.is_finite() && millis() <= deadline
}

pub async fn stop_installed<E, F>(
    original: OriginalStop,
    deployment: &str,
    box_id: String,
    effect: impl Fn(InstalledEffect) -> F,
) -> Result<(), StopFailure<InstalledFailure<E>>>
where
    F: Future<Output = Result<InstalledReply, E>>,
{
    let (row, binding) = original.source_wires().map_err(StopFailure::Evidence)?;
    let source = SourceCapture::new(row, binding, deployment, box_id)
        .ok_or(StopFailure::Evidence(UNCONFIRMED))?;
    let installed = Installed {
        source,
        deadline: Mutex::new(None),
        effect,
    };
    stop_journal(original, |action| installed.step(action)).await
}

impl<E, F, P> Installed<P>
where
    P: Fn(InstalledEffect) -> F,
    F: Future<Output = Result<InstalledReply, E>>,
{
    async fn step(&self, action: JournalEffect) -> Result<Evidence, InstalledFailure<E>> {
        let effect = match action {
            JournalEffect::Observe => return self.observe().await,
            JournalEffect::RetainStorage => InstalledEffect::RetainStorage,
            JournalEffect::Publish(change) => InstalledEffect::Publish {
                change,
                deadline: self.fresh_deadline()?,
            },
            JournalEffect::Stop(arguments) => InstalledEffect::Stop {
                arguments,
                deadline: self.fresh_deadline()?,
            },
        };
        self.acknowledge(effect).await?;
        Ok(Evidence::Acknowledged)
    }

    async fn observe(&self) -> Result<Evidence, InstalledFailure<E>> {
        self.acknowledge(InstalledEffect::QualifyImage).await?;
        let proof = self
            .source
            .observe(true, millis(), |command, arguments| async move {
                match (self.effect)(InstalledEffect::Read { command, arguments }).await {
                    Ok(InstalledReply::Read(wire)) => Ok(wire),
                    Ok(InstalledReply::Acknowledged) => Err(InstalledFailure::Refused(UNCONFIRMED)),
                    Err(error) => Err(InstalledFailure::Effect(error)),
                }
            })
            .await
            .map_err(|failure| match failure {
                Failure::Effect(EngineSourceError::Read(error)) => error,
                Failure::Effect(EngineSourceError::UnsupportedProbe) => {
                    InstalledFailure::Refused("DOCKER_PLAN_INIT_PROBE_UNSUPPORTED")
                }
                Failure::Client(error) => InstalledFailure::Client(error),
                Failure::Refused | Failure::Effect(EngineSourceError::Inspection) => {
                    InstalledFailure::Refused(UNCONFIRMED)
                }
            })?;
        let deadline = proof.deadline();
        if !observation_current(deadline) {
            return Err(InstalledFailure::Refused(UNCONFIRMED));
        }
        let evidence = match proof.observation() {
            Observation::Running { init, .. } => Evidence::Running(init.clone()),
            Observation::Stopped {
                terminal_state_digest,
            } => Evidence::Stopped(terminal_state_digest.clone()),
            Observation::ProviderUnavailable => return Err(InstalledFailure::Refused(UNCONFIRMED)),
        };
        *self
            .deadline
            .lock()
            .map_err(|_| InstalledFailure::Refused(UNCONFIRMED))? = Some(deadline);
        Ok(evidence)
    }

    async fn acknowledge(&self, effect: InstalledEffect) -> Result<(), InstalledFailure<E>> {
        match (self.effect)(effect)
            .await
            .map_err(InstalledFailure::Effect)?
        {
            InstalledReply::Acknowledged => Ok(()),
            InstalledReply::Read(_) => Err(InstalledFailure::Refused(
                "The original source effect was not acknowledged",
            )),
        }
    }

    fn fresh_deadline(&self) -> Result<f64, InstalledFailure<E>> {
        self.deadline
            .lock()
            .map_err(|_| InstalledFailure::Refused(UNCONFIRMED))?
            .filter(|deadline| observation_current(*deadline))
            .ok_or(InstalledFailure::Refused(UNCONFIRMED))
    }
}
