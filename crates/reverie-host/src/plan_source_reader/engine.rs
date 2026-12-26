//! Translate journal-owned source-reader effects into fixed Engine requests.
use super::{Action, Effect, Failure, Reader, Result, UNEXPECTED, configuration::Configuration};
use crate::plan_source_observation::native_init_arguments;
use reverie_contracts::plan_move_transition::{CursorPublication, ReaderJournal, ReaderState};
use reverie_core::ids::ContainerId;
use reverie_worker_client_manifest::ENTRY;
use serde_json::value::RawValue;
use std::future::Future;

const BOX_LABEL: &str = "reverie.box.plan-source.box";
const READ_LIMIT: usize = 512 * 1024;

/// Effects for the Engine and the original actor's custody ports.
pub enum Transport {
    Create { name: String, configuration: String },
    Run(Vec<String>),
    CheckHome,
    CheckAccount,
    Publish(CursorPublication),
}

pub struct Engine<'a> {
    configuration: &'a Configuration,
}

impl<'a> Engine<'a> {
    pub fn new(configuration: &'a Configuration) -> Self {
        Self { configuration }
    }

    pub async fn lifecycle<E, F>(
        &self,
        action: Action,
        cursor: &str,
        transport: impl Fn(Transport) -> F,
    ) -> Result<bool, E>
    where
        F: Future<Output = std::result::Result<Option<String>, E>>,
    {
        let state = self.journal(cursor)?;
        super::drive(action, state, |effect| self.dispatch(effect, &transport))
            .await
            .map_err(flatten)
    }

    /// The same journal cursor fences both observations around a private exec.
    /// The caller checks actor authority and cursor currency for every port.
    pub async fn read<E, F>(
        &self,
        cursor: &str,
        arguments: Vec<String>,
        transport: impl Fn(Transport) -> F,
    ) -> Result<String, E>
    where
        F: Future<Output = std::result::Result<Option<String>, E>>,
    {
        let state = self.journal(cursor)?;
        let ReaderState::Running(id, _) = state.state() else {
            return Err(super::NOT_OPEN.into());
        };
        validate_arguments(&arguments)?;
        let request = self.read_request(id, arguments);
        let mut reader = Reader {
            journal: state,
            effect: |effect| self.dispatch(effect, &transport),
        };
        reader.verify().await.map_err(flatten)?;
        let wire = receive(transport(request).await)?;
        if wire.len() > READ_LIMIT {
            return Err("DOCKER_PLAN_SOURCE_READ_TOO_LARGE".into());
        }
        reader.verify().await.map_err(flatten)?;
        serde_json::from_str::<&RawValue>(&wire)
            .map_err(|_| Failure::from("DOCKER_PLAN_SOURCE_READ_MALFORMED"))?;
        Ok(wire)
    }

    fn journal(&self, cursor: &str) -> std::result::Result<ReaderJournal, &'static str> {
        let box_id = self.configuration.labels()[BOX_LABEL]
            .as_str()
            .ok_or(super::MISMATCH)?;
        ReaderJournal::parse(cursor, box_id, &self.configuration.value().to_string())
    }

    fn read_request(&self, id: &ContainerId, data: Vec<String>) -> Transport {
        let mut arguments = super::arguments(&[
            "exec",
            id.as_str(),
            ENTRY,
            "worker-client",
            "plan-source-read",
            "--expected-digest",
            self.configuration.manifest(),
        ]);
        arguments.extend(data);
        Transport::Run(arguments)
    }

    async fn dispatch<E, F>(
        &self,
        effect: Effect,
        transport: &impl Fn(Transport) -> F,
    ) -> Result<Option<String>, E>
    where
        F: Future<Output = std::result::Result<Option<String>, E>>,
    {
        let request = match effect {
            Effect::Create(name) => Transport::Create {
                name,
                configuration: self.configuration.value().to_string(),
            },
            Effect::Command(args) => {
                transport(Transport::Run(args))
                    .await
                    .map_err(Failure::Effect)?;
                return Ok(None);
            }
            Effect::ReadCommand(args) => Transport::Run(args),
            Effect::Inspect(id) => return self.inspect(id, transport).await.map(Some),
            Effect::Init(id) => Transport::Run(native_init_arguments(&id)),
            Effect::CheckHome => Transport::CheckHome,
            Effect::CheckAccount => Transport::CheckAccount,
            Effect::Publish(change) => Transport::Publish(change),
        };
        transport(request).await.map_err(Failure::Effect)
    }

    async fn inspect<E, F>(
        &self,
        id: ContainerId,
        transport: &impl Fn(Transport) -> F,
    ) -> Result<String, E>
    where
        F: Future<Output = std::result::Result<Option<String>, E>>,
    {
        let arguments = super::arguments(&["container", "inspect", id.as_str()]);
        let wire = receive(transport(Transport::Run(arguments)).await)?;
        self.configuration
            .observed_state(&id, &wire)
            .map(|state| state.to_string())
            .map_err(Failure::from)
    }
}

fn validate_arguments(arguments: &[String]) -> std::result::Result<(), &'static str> {
    let valid_mode = matches!(
        arguments.first().map(String::as_str),
        Some("home" | "context" | "auth")
    );
    if valid_mode
        && arguments.len() == 13
        && arguments
            .iter()
            .all(|field| field.len() <= 32768 && !field.contains('\0'))
    {
        return Ok(());
    }
    Err("DOCKER_PLAN_SOURCE_READ_ARGUMENTS")
}

fn receive<E>(reply: std::result::Result<Option<String>, E>) -> Result<String, E> {
    reply
        .map_err(Failure::Effect)?
        .ok_or_else(|| UNEXPECTED.into())
}

fn flatten<E>(failure: Failure<Failure<E>>) -> Failure<E> {
    match failure {
        Failure::Evidence(code) => Failure::Evidence(code),
        Failure::Effect(failure) => failure,
    }
}
