//! One contained credential installer, fenced by its original journal task.
use super::Refusal;
use reverie_contracts::{
    docker_worker_credential::hex32,
    plan_install_receipt::{Mode, Receipt, Scope},
};
use serde::{Deserialize, Serialize};
use std::future::Future;

const UNCONFIRMED: &str = "DOCKER_PLAN_INSTALL_UNCONFIRMED";
const TASK_CHANGED: &str = "DOCKER_PLAN_INSTALL_TASK_CHANGED";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    pending: Task,
    retained: Option<Task>,
    scope: Scope,
    home_dev: String,
    home_ino: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Task {
    role: Role,
    name: String,
    image_id: String,
    configuration_digest: String,
    phase: Phase,
    #[serde(skip_serializing_if = "Option::is_none")]
    container_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result_digest: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Role {
    IdentityHelper,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Phase {
    CreateIssued,
    Created,
    StartIssued,
    Completed,
}

#[derive(Serialize)]
#[serde(
    tag = "action",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Step {
    Write {
        before: Option<Task>,
        after: Box<Task>,
    },
    Find,
    Create,
    VerifyFixed {
        container_id: String,
    },
    VerifyCreated {
        container_id: String,
    },
    Start {
        container_id: String,
    },
    ReadInitial {
        container_id: String,
        result_digest: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Reply {
    Written { task: Option<Task> },
    Container { id: String },
    Absent,
    Acknowledged,
    Observed { wire: String },
}

pub async fn install<E, F>(
    wire: &str,
    mut effect: impl FnMut(Step) -> F,
) -> Result<Receipt, Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let mut request = Request::read(wire).map_err(Refusal::Evidence)?;
    let fresh = request.retained.is_none();
    let task = match request.retained.take() {
        Some(task) => task,
        None => write(None, request.pending.clone(), &mut effect).await?,
    };
    let task = if task.phase == Phase::CreateIssued {
        allocate(task, fresh, &mut effect).await?
    } else {
        task
    };
    if task.phase == Phase::Completed {
        return observe(&request, &task, &mut effect).await;
    }
    let issued = if task.phase == Phase::Created {
        start(task, &mut effect).await?
    } else {
        task
    };
    let receipt = observe(&request, &issued, &mut effect).await?;
    let done = Task {
        phase: Phase::Completed,
        result_digest: Some(receipt.digest().ok_or(Refusal::Evidence(UNCONFIRMED))?),
        ..issued.clone()
    };
    write(Some(issued), done, &mut effect).await?;
    Ok(receipt)
}

impl Request {
    fn read(wire: &str) -> Result<Self, &'static str> {
        if wire.len() > 4096 {
            return Err(UNCONFIRMED);
        }
        let request: Self = serde_json::from_str(wire).map_err(|_| UNCONFIRMED)?;
        if !request.pending.valid() || request.pending.phase != Phase::CreateIssued {
            return Err(UNCONFIRMED);
        }
        if let Some(task) = &request.retained {
            if !task.same_helper(&request.pending) {
                return Err(TASK_CHANGED);
            }
            if !task.valid() {
                return Err(UNCONFIRMED);
            }
        }
        Ok(request)
    }
}

impl Task {
    fn valid(&self) -> bool {
        let bound = self
            .name
            .strip_prefix("reverie-boxed-identity-")
            .and_then(hex32)
            .is_some()
            && self
                .image_id
                .strip_prefix("sha256:")
                .and_then(hex32)
                .is_some()
            && hex32(&self.configuration_digest).is_some();
        bound
            && match self.phase {
                Phase::CreateIssued => self.container_id.is_none() && self.result_digest.is_none(),
                Phase::Created | Phase::StartIssued => {
                    self.container_id.as_deref().and_then(hex32).is_some()
                        && self.result_digest.is_none()
                }
                Phase::Completed => {
                    self.container_id.as_deref().and_then(hex32).is_some()
                        && self.result_digest.as_deref().and_then(hex32).is_some()
                }
            }
    }

    fn same_helper(&self, pending: &Self) -> bool {
        self.name == pending.name
            && self.image_id == pending.image_id
            && self.configuration_digest == pending.configuration_digest
    }

    fn id<E>(&self) -> Result<String, Refusal<E>> {
        self.container_id
            .clone()
            .ok_or(Refusal::Evidence(UNCONFIRMED))
    }
}

async fn allocate<E, F>(
    task: Task,
    fresh: bool,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<Task, Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let found = effect(Step::Find).await.map_err(Refusal::Effect)?;
    let candidate = match found {
        Reply::Absent if fresh => effect(Step::Create).await.map_err(Refusal::Effect)?,
        Reply::Absent => return Err(Refusal::Evidence("DOCKER_PLAN_INSTALL_CREATE_UNCONFIRMED")),
        observed => observed,
    };
    let Reply::Container { id } = candidate else {
        return Err(Refusal::Evidence(UNCONFIRMED));
    };
    if hex32(&id).is_none() {
        return Err(Refusal::Evidence(UNCONFIRMED));
    }
    acknowledged(
        effect(Step::VerifyFixed {
            container_id: id.clone(),
        })
        .await,
    )?;
    let created = Task {
        phase: Phase::Created,
        container_id: Some(id),
        ..task.clone()
    };
    write(Some(task), created, effect).await
}

async fn start<E, F>(task: Task, effect: &mut impl FnMut(Step) -> F) -> Result<Task, Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let container_id = task.id()?;
    acknowledged(
        effect(Step::VerifyCreated {
            container_id: container_id.clone(),
        })
        .await,
    )?;
    let pending = Task {
        phase: Phase::StartIssued,
        ..task.clone()
    };
    let issued = write(Some(task), pending, effect).await?;
    acknowledged(effect(Step::Start { container_id }).await)?;
    Ok(issued)
}

async fn observe<E, F>(
    request: &Request,
    task: &Task,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<Receipt, Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let Reply::Observed { wire } = effect(Step::ReadInitial {
        container_id: task.id()?,
        result_digest: task.result_digest.clone(),
    })
    .await
    .map_err(Refusal::Effect)?
    else {
        return Err(Refusal::Evidence(UNCONFIRMED));
    };
    let receipt = Receipt::read(&wire, Mode::Initial).ok_or(Refusal::Evidence(UNCONFIRMED))?;
    if !receipt.matches_scope(&request.scope)
        || !receipt.matches_home(&request.home_dev, &request.home_ino)
    {
        return Err(Refusal::Evidence(UNCONFIRMED));
    }
    if let Some(expected) = &task.result_digest
        && receipt.digest().as_ref() != Some(expected)
    {
        return Err(Refusal::Evidence("DOCKER_PLAN_INSTALL_ACK_CHANGED"));
    }
    Ok(receipt)
}

async fn write<E, F>(
    before: Option<Task>,
    after: Task,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<Task, Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    match effect(Step::Write {
        before,
        after: Box::new(after.clone()),
    })
    .await
    .map_err(Refusal::Effect)?
    {
        Reply::Written { task: Some(task) } if task == after => Ok(task),
        _ => Err(Refusal::Evidence(TASK_CHANGED)),
    }
}

fn acknowledged<E>(result: Result<Reply, E>) -> Result<(), Refusal<E>> {
    match result.map_err(Refusal::Effect)? {
        Reply::Acknowledged => Ok(()),
        _ => Err(Refusal::Evidence(UNCONFIRMED)),
    }
}

#[cfg(test)]
mod tests;
