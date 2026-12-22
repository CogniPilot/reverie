//! Drive the original read-only helper through its checked plan journal.
use reverie_contracts::{
    docker_worker_selection::{digest_value, plan_source_start_ticks},
    js_json::{Object, Value},
    plan_move_transition::{CursorPublication, ReaderJournal, ReaderState},
};
use reverie_core::{ids::ContainerId, plan_move::source::Init};
use std::future::Future;

pub mod configuration;
pub mod engine;
mod inspection;
#[cfg(test)]
mod tests;

const MISMATCH: &str = "DOCKER_PLAN_SOURCE_HOLDER_CURSOR_MISMATCH";
const MISSING: &str = "DOCKER_PLAN_SOURCE_HOLDER_CURSOR_MISSING";
const NOT_OPEN: &str = "DOCKER_PLAN_SOURCE_HOLDER_NOT_OPEN";
const RESTARTED: &str = "DOCKER_PLAN_SOURCE_HOLDER_RESTARTED";
const CHANGED: &str = "DOCKER_PLAN_SOURCE_HOLDER_STATE_CHANGED";
const UNEXPECTED: &str = "DOCKER_PLAN_SOURCE_HOLDER_UNEXPECTED";
const UNCONFIRMED_CREATE: &str = "DOCKER_PLAN_SOURCE_HOLDER_CREATE_UNCONFIRMED";

pub enum Effect {
    Create(String),
    Command(Vec<String>),
    ReadCommand(Vec<String>),
    Inspect(ContainerId),
    Init(ContainerId),
    CheckHome,
    CheckAccount,
    Publish(CursorPublication),
}

#[derive(Debug)]
pub enum Failure<E> {
    Evidence(&'static str),
    Effect(E),
}

impl<E> From<&'static str> for Failure<E> {
    fn from(reason: &'static str) -> Self {
        Self::Evidence(reason)
    }
}

type Result<T, E> = std::result::Result<T, Failure<E>>;

pub enum Action {
    Open,
    Inspect,
    Close,
    Verify,
}

/// Returns true when the open operation has a running reader. Publication
/// acknowledgments must come from the existing journal's exact cursor CAS.
pub async fn drive<E, F>(
    action: Action,
    journal: ReaderJournal,
    effect: impl FnMut(Effect) -> F,
) -> Result<bool, E>
where
    F: Future<Output = std::result::Result<Option<String>, E>>,
{
    let mut reader = Reader { journal, effect };
    match action {
        Action::Open => reader.open().await,
        Action::Inspect => reader.inspect().await.map(|()| false),
        Action::Close => reader.close().await.map(|()| false),
        Action::Verify => reader.verify().await.map(|()| false),
    }
}

struct Reader<T> {
    journal: ReaderJournal,
    effect: T,
}

impl<E, F, T> Reader<T>
where
    T: FnMut(Effect) -> F,
    F: Future<Output = std::result::Result<Option<String>, E>>,
{
    async fn open(&mut self) -> Result<bool, E> {
        self.require_created().await?;
        let state = self.journal.state().clone();
        let id = match state {
            ReaderState::Closed(..) | ReaderState::CloseIssued(..) => {
                self.close().await?;
                return Ok(false);
            }
            ReaderState::Created(id) => {
                self.maybe_start(&id).await?;
                id
            }
            ReaderState::StartIssued(id) | ReaderState::Running(id, _) => id,
            _ => return Err(MISSING.into()),
        };
        let init = self.running(&id).await?;
        match self.journal.state() {
            ReaderState::Running(_, original) if *original != init => Err(RESTARTED.into()),
            ReaderState::Running(..) => Ok(true),
            _ => self
                .publish(ReaderState::Running(id, init))
                .await
                .map(|()| true),
        }
    }

    async fn require_created(&mut self) -> Result<(), E> {
        let id = match self.journal.state() {
            ReaderState::Missing => {
                self.publish(ReaderState::CreateIssued(None)).await?;
                let response = self
                    .read(Effect::Create(self.journal.name().to_owned()))
                    .await?;
                ContainerId::parse(&response).map_err(|_| UNEXPECTED)?
            }
            ReaderState::CreateIssued(_) => {
                // Observe the original deterministic name after an uncertain CREATE.
                let id = self.find().await?.ok_or(UNCONFIRMED_CREATE)?;
                self.inspect_state(&id).await?;
                id
            }
            _ => return Ok(()),
        };
        self.publish(ReaderState::Created(id)).await
    }

    async fn maybe_start(&mut self, id: &ContainerId) -> Result<(), E> {
        let state = self.inspect_state(id).await?;
        if inspection::is_running(&state) {
            return Ok(());
        }
        if !inspection::inactive(&state, "created") {
            return Err(CHANGED.into());
        }
        self.publish(ReaderState::StartIssued(id.clone())).await?;
        self.ack(Effect::Command(arguments(&[
            "container",
            "start",
            id.as_str(),
        ])))
        .await
    }

    async fn close(&mut self) -> Result<(), E> {
        let (id, init) = match self.journal.state().clone() {
            ReaderState::Closed(id, _, digest) => return self.require_terminal(&id, &digest).await,
            ReaderState::Running(id, init) => {
                self.verify().await?;
                self.publish(ReaderState::CloseIssued(id.clone(), init.clone()))
                    .await?;
                self.ack(Effect::Command(arguments(&[
                    "container",
                    "stop",
                    "--time",
                    "2",
                    id.as_str(),
                ])))
                .await?;
                (id, init)
            }
            ReaderState::CloseIssued(id, init) => (id, init),
            ReaderState::Missing | ReaderState::CreateIssued(None) => return Err(NOT_OPEN.into()),
            _ => return Err(MISMATCH.into()),
        };
        let digest = self.terminal(&id).await?;
        self.publish(ReaderState::Closed(id, Some(init), digest))
            .await
    }

    async fn inspect(&mut self) -> Result<(), E> {
        let state = self.journal.state().clone();
        let id = match &state {
            ReaderState::Missing => return Ok(()),
            ReaderState::CreateIssued(None) => self.find().await?.ok_or(UNEXPECTED)?,
            ReaderState::CreateIssued(Some(id))
            | ReaderState::Created(id)
            | ReaderState::StartIssued(id)
            | ReaderState::Running(id, _)
            | ReaderState::CloseIssued(id, _)
            | ReaderState::Closed(id, _, _) => id.clone(),
        };
        let observed = self.inspect_state(&id).await?;
        if inspection::is_running(&observed) {
            return self.inspect_running(&id, state).await;
        }
        if inspection::status(&observed, "created") {
            return self.inspect_created(&id, state, &observed).await;
        }
        match state {
            ReaderState::Closed(_, _, digest) => self.require_terminal(&id, &digest).await,
            ReaderState::CloseIssued(..) => self.terminal(&id).await.map(drop),
            _ => Err(MISMATCH.into()),
        }
    }

    async fn inspect_running(&mut self, id: &ContainerId, state: ReaderState) -> Result<(), E> {
        if matches!(
            state,
            ReaderState::Closed(..) | ReaderState::CloseIssued(..)
        ) {
            return Err(MISMATCH.into());
        }
        let init = self.running(id).await?;
        if matches!(state, ReaderState::Running(_, original) if original != init) {
            return Err(RESTARTED.into());
        }
        Ok(())
    }

    async fn verify(&mut self) -> Result<(), E> {
        let ReaderState::Running(id, original) = self.journal.state().clone() else {
            return Err(NOT_OPEN.into());
        };
        self.ack(Effect::CheckHome).await?;
        if self.running(&id).await? != original {
            return Err(RESTARTED.into());
        }
        self.ack(Effect::CheckAccount).await
    }

    async fn inspect_created(
        &mut self,
        id: &ContainerId,
        state: ReaderState,
        first: &Object,
    ) -> Result<(), E> {
        if !matches!(
            state,
            ReaderState::CreateIssued(_) | ReaderState::Created(_)
        ) || !inspection::inactive(first, "created")
        {
            return Err(MISMATCH.into());
        }
        let last = self.inspect_state(id).await?;
        inspection::unchanged(first, &last)
    }

    async fn require_terminal(&mut self, id: &ContainerId, digest: &str) -> Result<(), E> {
        if self.terminal(id).await? != digest {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    async fn terminal(&mut self, id: &ContainerId) -> Result<String, E> {
        let first = self.inspect_state(id).await?;
        inspection::require_exited(&first)?;
        let last = self.inspect_state(id).await?;
        inspection::require_exited(&last)?;
        inspection::unchanged(&first, &last)?;
        Ok(digest_value(&Value::Object(last)))
    }

    async fn inspect_state(&mut self, id: &ContainerId) -> Result<Object, E> {
        let wire = self.read(Effect::Inspect(id.clone())).await?;
        inspection::decode(&wire).ok_or_else(|| UNEXPECTED.into())
    }

    async fn running(&mut self, id: &ContainerId) -> Result<Init, E> {
        let first = self.inspect_state(id).await?;
        let pid = inspection::running_pid(&first).ok_or("DOCKER_PLAN_SOURCE_HOLDER_NOT_RUNNING")?;
        let start_ticks = self.init_ticks(id).await?;
        let last = self.inspect_state(id).await?;
        if !inspection::same_state(&first, &last) || start_ticks != self.init_ticks(id).await? {
            return Err(RESTARTED.into());
        }
        Ok(Init { pid, start_ticks })
    }

    async fn init_ticks(&mut self, id: &ContainerId) -> Result<String, E> {
        let wire = self.read(Effect::Init(id.clone())).await?;
        plan_source_start_ticks(&wire)
            .ok_or_else(|| "DOCKER_PLAN_SOURCE_HOLDER_INIT_UNCONFIRMED".into())
    }

    async fn find(&mut self) -> Result<Option<ContainerId>, E> {
        let filter = format!("name=^/{}$", self.journal.name());
        let wire = self
            .read(Effect::ReadCommand(arguments(&[
                "container",
                "ls",
                "--all",
                "--quiet",
                "--no-trunc",
                "--filter",
                &filter,
            ])))
            .await?;
        let mut ids = wire.split_whitespace();
        let selected = ids
            .next()
            .map(ContainerId::parse)
            .transpose()
            .map_err(|_| UNEXPECTED)?;
        if ids.next().is_some() {
            return Err(UNEXPECTED.into());
        }
        Ok(selected)
    }

    async fn publish(&mut self, state: ReaderState) -> Result<(), E> {
        let change = self.journal.publish(state)?;
        self.ack(Effect::Publish(change)).await
    }

    async fn read(&mut self, effect: Effect) -> Result<String, E> {
        (self.effect)(effect)
            .await
            .map_err(Failure::Effect)?
            .ok_or_else(|| UNEXPECTED.into())
    }

    async fn ack(&mut self, effect: Effect) -> Result<(), E> {
        match (self.effect)(effect).await.map_err(Failure::Effect)? {
            None => Ok(()),
            Some(_) => Err(UNEXPECTED.into()),
        }
    }
}

fn arguments(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}
