//! Recover the exact selected boxed worker from the installed Office stores.

use crate::{
    boxed_recovery, cli_registry,
    error::{Result, StoreError, StoreFault},
    main_state,
    owner_account::office_identity::read_company,
    owner_stop::OwnerStopJournal,
    plan_move_journal::{company::held_target_scope, status},
    terminal_receipts,
};
use reverie_contracts::{
    boxed_provider::{MountedHome, Namespace, Probe},
    docker_worker_credential::WorkerBinding,
    docker_worker_selection::{
        CompanyWorkers, GoalSubscription, SelectedWorker, SourceHolds, SourceObservation,
        digest_value,
    },
    docker_worker_source::StockProvider,
    js_json::{self, Value},
    worker_image_switch::WorkerImageId,
};
use reverie_core::ids::{NativeOperationId, ProfileSessionId};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::path::Path;

mod fresh_launch;
mod plan_preview;
pub use fresh_launch::FreshLaunch;
pub use plan_preview::{PlanPreviewSource, plan_preview_source, published_laptop_images};

#[cfg(test)]
mod tests;

#[derive(PartialEq, Eq)]
pub struct Candidate {
    worker: SelectedWorker,
    image: WorkerImageId,
    provider: StockProvider,
    namespace: Namespace,
    source: String,
    subscription: Option<GoalSubscription>,
    goal_extra_usage: bool,
    fresh_launch: Option<FreshLaunch>,
}

impl Candidate {
    pub fn binding(&self) -> &WorkerBinding {
        self.worker.binding()
    }

    pub fn image(&self) -> &WorkerImageId {
        &self.image
    }

    pub fn home(&self) -> Option<&MountedHome> {
        self.worker.home()
    }

    pub fn provider(&self) -> StockProvider {
        self.provider
    }

    pub fn provider_source_digest(&self) -> &str {
        &self.source
    }

    pub fn goal_subscription(&self) -> Option<&GoalSubscription> {
        self.subscription.as_ref()
    }

    pub fn goal_extra_usage_allowed(&self) -> bool {
        self.goal_extra_usage
    }

    pub fn fresh_launch(&self) -> Option<&FreshLaunch> {
        self.fresh_launch.as_ref()
    }

    fn bind_recovery_plan(&mut self, scope: &str) {
        let parts = ["plan-target-recovery-v1", &self.source, scope]
            .into_iter()
            .map(|part| Value::String(part.encode_utf16().collect()))
            .collect();
        self.source = digest_value(&Value::Array(parts));
    }

    pub fn probe(&self) -> Option<Probe> {
        Some(Probe {
            session: ProfileSessionId::parse(&self.binding().session_id).ok()?,
            operation: NativeOperationId::parse(self.worker.operation()).ok()?,
            hooks: self.provider.hooks(),
            namespace: self.namespace,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Holds {
    #[serde(default)]
    employee_recovery_operations: Vec<Recovery>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recovery {
    employee_id: String,
    version: u8,
    application: Option<Application>,
}

#[derive(Deserialize)]
struct Application {
    state: String,
}

impl Recovery {
    fn holds(&self, employee: &str) -> bool {
        self.employee_id == employee
            && (self.version != 2
                || self
                    .application
                    .as_ref()
                    .is_none_or(|app| app.state != "completed-stopped"))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    mode: Option<String>,
    status: String,
    pane_exit: Option<Box<RawValue>>,
    docker: SavedDocker,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedDocker {
    container_name: String,
    continuation: Continuation,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Continuation {
    employee_id: String,
    operation_id: String,
    session_generation: u64,
    plan_replacement: Option<SavedPlan>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedPlan {
    runtime_namespace: Option<String>,
}

impl Session {
    fn mode(&self) -> &str {
        self.mode.as_deref().unwrap_or("claude")
    }

    fn selects(&self, worker: &SelectedWorker, namespace: Namespace) -> bool {
        self.status != "stopped" && self.pane_exit.is_none() && self.binds(worker, namespace)
    }

    fn binds(&self, worker: &SelectedWorker, namespace: Namespace) -> bool {
        let binding = worker.binding();
        let saved = &self.docker.continuation;
        let saved_namespace = saved
            .plan_replacement
            .as_ref()
            .and_then(|plan| plan.runtime_namespace.as_deref());
        self.docker.container_name == binding.container_id
            && saved.employee_id == binding.employee_id
            && saved.operation_id == worker.operation()
            && saved.session_generation == binding.session_generation
            && Namespace::parse(saved_namespace).ok() == Some(namespace)
    }
}

/// Read saved state only as a candidate. The caller must separately observe the
/// live provider and the current credential issuer before admitting a request.
pub fn candidate(root: &Path, claimed: &WorkerBinding) -> Result<Option<Candidate>> {
    if !claimed.valid() || claimed.owner.is_some() {
        return Ok(None);
    }
    Ok(scheduled_candidate(root, &claimed.session_id)?
        .filter(|candidate| candidate.binding() == claimed))
}

/// A delivery tick starts from the installed roster and saved continuation.
/// The resulting candidate still requires a live provider observation.
pub fn scheduled_candidate(root: &Path, session_id: &str) -> Result<Option<Candidate>> {
    scheduled(root, session_id, Scheduled::Delivery)
}

pub fn goal_candidate(root: &Path, session_id: &str) -> Result<Option<Candidate>> {
    scheduled(root, session_id, Scheduled::Goal(None))
}

pub fn reserved_goal_candidate(
    root: &Path,
    session_id: &str,
    reservation: &terminal_receipts::Reservation,
) -> Result<Option<Candidate>> {
    scheduled(root, session_id, Scheduled::Goal(Some(reservation)))
}

/// One installed worker and the current recovery journal for its saved session.
/// Engine and pane proofs still belong to the recovery transport.
pub struct RecoveryCandidate {
    worker: Candidate,
    attempt: Option<boxed_recovery::Attempt>,
}

impl RecoveryCandidate {
    pub fn worker(&self) -> &Candidate {
        &self.worker
    }

    pub fn attempt(&self) -> Option<&boxed_recovery::Attempt> {
        self.attempt
            .as_ref()
            .filter(|attempt| !attempt.phase().terminal())
    }

    pub fn same_recovery(&self, other: &Self) -> bool {
        self.worker == other.worker
            && self
                .attempt()
                .map(boxed_recovery::Attempt::fresh_conversation)
                == other
                    .attempt()
                    .map(boxed_recovery::Attempt::fresh_conversation)
    }
}

/// Read a recovery hold only for the exact installed worker whose journal owns it.
pub fn recovery_candidate(
    root: &Path,
    session: &ProfileSessionId,
) -> Result<Option<RecoveryCandidate>> {
    discover_recovery(root, session, false)
}

/// Read authority to start recovery from the canonical owner policy as well as
/// the installed worker. An issued recovery uses the journal lookup instead.
pub fn fresh_recovery_candidate(
    root: &Path,
    session: &ProfileSessionId,
) -> Result<Option<RecoveryCandidate>> {
    discover_recovery(root, session, true)
}

pub fn fresh_recovery_sessions(root: &Path) -> Result<Vec<ProfileSessionId>> {
    let Some(company) = read_company::<Box<RawValue>>(root)? else {
        return Ok(Vec::new());
    };
    let directory = CompanyWorkers::parse(company.get()).map_err(|_| invalid())?;
    let mut sessions: Vec<_> = directory
        .fresh_recovery_sessions()
        .filter_map(|id| ProfileSessionId::parse(id).ok())
        .collect();
    sessions.sort_unstable();
    sessions.dedup();
    Ok(sessions)
}

fn discover_recovery(
    root: &Path,
    session: &ProfileSessionId,
    fresh: bool,
) -> Result<Option<RecoveryCandidate>> {
    let journal = boxed_recovery::Journal::new(root, session);
    let attempt = journal.inspect()?;
    let active = attempt
        .as_ref()
        .filter(|attempt| !attempt.phase().terminal());
    let Some(worker) = scheduled(
        root,
        session.as_str(),
        Scheduled::Recovery { active, fresh },
    )?
    else {
        return Ok(None);
    };
    let Some(probe) = worker.probe() else {
        return Ok(None);
    };
    if active.is_some_and(|attempt| {
        attempt.original_decision().is_none() || !attempt.selects(session, &probe.operation)
    }) || journal.inspect()? != attempt
    {
        return Ok(None);
    }
    Ok(Some(RecoveryCandidate { worker, attempt }))
}

pub fn goal_sessions(root: &Path) -> Result<Vec<String>> {
    let Some(company) = read_company::<Box<RawValue>>(root)? else {
        return Ok(Vec::new());
    };
    let directory = CompanyWorkers::parse(company.get()).map_err(|_| invalid())?;
    if !directory.goals_enabled() {
        return Ok(Vec::new());
    }
    let mut ids: Vec<_> = directory.goal_sessions().map(str::to_owned).collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// The one employee whose saved session this is, from the company record; none when unbound or ambiguous.
pub fn employee_for_session(root: &Path, session_id: &str) -> Result<Option<String>> {
    if ProfileSessionId::parse(session_id).is_err() {
        return Ok(None);
    }
    let Some(company) = read_company::<Box<RawValue>>(root)? else {
        return Ok(None);
    };
    let directory = CompanyWorkers::parse(company.get()).map_err(|_| invalid())?;
    Ok(directory
        .employee_for_session(session_id)
        .map(str::to_owned))
}

#[derive(Clone, Copy)]
enum Scheduled<'a> {
    Delivery,
    Goal(Option<&'a terminal_receipts::Reservation>),
    Recovery {
        active: Option<&'a boxed_recovery::Attempt>,
        fresh: bool,
    },
}

impl Scheduled<'_> {
    fn input_unavailable(self, root: &Path, session: &str) -> Result<bool> {
        let expected = match self {
            Self::Goal(expected) => expected,
            _ => None,
        };
        Ok((!matches!(
            self,
            Self::Recovery {
                active: Some(_),
                ..
            }
        ) && boxed_recovery::input_held(root, session))
            || terminal_receipts::input_hold(root, session)?
                .pending
                .as_ref()
                != expected)
    }
}

fn scheduled(root: &Path, session_id: &str, purpose: Scheduled<'_>) -> Result<Option<Candidate>> {
    if ProfileSessionId::parse(session_id).is_err() {
        return Ok(None);
    }
    let Some(company) = read_company::<Box<RawValue>>(root)? else {
        return Ok(None);
    };
    let directory = CompanyWorkers::parse(company.get()).map_err(|_| invalid())?;
    let Some(employee) = directory.employee_for_session(session_id) else {
        return Ok(None);
    };
    let goal = matches!(purpose, Scheduled::Goal(_));
    let recovery = matches!(purpose, Scheduled::Recovery { .. });
    let fresh = matches!(purpose, Scheduled::Recovery { fresh: true, .. });
    if (goal && !directory.allows_goal(employee))
        || (recovery && !directory.allows_recovery(employee))
        || (fresh && !directory.allows_fresh_recovery(employee))
    {
        return Ok(None);
    }
    let holds: Holds = serde_json::from_str(company.get()).map_err(|_| invalid())?;
    if holds
        .employee_recovery_operations
        .iter()
        .any(|row| row.holds(employee))
        || OwnerStopJournal::new(root.join("owner-stops")).pending(session_id)
        || purpose.input_unavailable(root, session_id)?
    {
        return Ok(None);
    }
    let Some(saved) = selected_session(root, session_id)? else {
        return Ok(None);
    };
    let session: Session = serde_json::from_str(&saved).map_err(|_| invalid())?;
    let Some(provider) = stock_provider(root, session.mode())? else {
        return Ok(None);
    };
    if (goal || recovery) && provider != StockProvider::Claude {
        return Ok(None);
    }
    let plan = if recovery && status::holds_worker(root, employee)? {
        let Some(scope) = held_target_scope(root, employee, session_id, company.get(), &saved)?
        else {
            return Ok(None);
        };
        Some(scope)
    } else {
        None
    };
    let fresh_launch = if fresh {
        let Some(launch) = FreshLaunch::read(&saved, session_id, plan.as_ref()) else {
            return Ok(None);
        };
        Some(launch)
    } else {
        None
    };
    Ok(
        select(&directory, employee, session_id, saved, &session, provider).map(|mut candidate| {
            candidate.fresh_launch = fresh_launch;
            if let Some(plan) = plan {
                candidate.bind_recovery_plan(plan.digest());
            }
            if goal {
                candidate.subscription = directory.goal_subscription(employee);
                candidate.goal_extra_usage = directory.goal_extra_usage_allowed();
            }
            candidate
        }),
    )
}

fn select(
    directory: &CompanyWorkers,
    employee: &str,
    session_id: &str,
    saved: String,
    session: &Session,
    provider: StockProvider,
) -> Option<Candidate> {
    let existing = directory.existing_provider(
        employee,
        None,
        |id| {
            (id == session_id).then_some(SourceHolds {
                recovery_available: true,
                stop_pending: false,
            })
        },
        |_| {
            Some(SourceObservation {
                saved,
                protocol: provider.protocol(),
            })
        },
    )?;
    let worker = existing.selected_worker()?;
    let namespace = existing.runtime_namespace()?;
    let image = WorkerImageId::parse(worker.image()).ok()?;
    if !session.selects(&worker, namespace) || !existing.agrees_with_mode(session.mode()) {
        return None;
    }
    Some(Candidate {
        worker,
        image,
        provider,
        namespace,
        source: existing.subject().provider_source_digest.clone(),
        subscription: None,
        goal_extra_usage: false,
        fresh_launch: None,
    })
}

fn selected_session(root: &Path, id: &str) -> Result<Option<String>> {
    let Some(sessions) = main_state::sessions(root)? else {
        return Ok(None);
    };
    Ok(sessions.get(id).map(|value| {
        let mut wire = String::new();
        js_json::stringify(value, &mut wire);
        wire
    }))
}

fn stock_provider(root: &Path, mode: &str) -> Result<Option<StockProvider>> {
    let Some(provider) = StockProvider::from_mode(mode) else {
        return Ok(None);
    };
    let Some(entries) = cli_registry::overrides(root)? else {
        return Ok(Some(provider));
    };
    Ok(match entries.get(mode) {
        None => Some(provider),
        Some(Value::Object(value)) if value.is_empty() => Some(provider),
        _ => None,
    })
}

fn invalid() -> StoreError {
    StoreError::Refused(StoreFault::Changed)
}
