//! Correlate an installed worker publication with the selected employee and terminal.
use crate::{
    boxed_provider::MountedHome,
    docker_worker_credential::{WorkerBinding, WorkerOwner},
    js_json,
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

mod company;
mod plan_source;
pub use company::{
    CompanyWorkers, ExistingProvider, GoalSubscription, PlanMoveSource, SourceHolds,
    SourceObservation, Subject,
};
pub use plan_source::{PlanSource, PlanSourceScope, PlanSourceStamp, RecordImage};

#[cfg(test)]
mod tests;

/// Fingerprint used by the boxed continuation journal. ECMAScript array-index
/// enumeration follows the UTF-16 sort, including in nested object values.
pub fn digest(wire: &str) -> Result<String, js_json::ParseError> {
    let value = js_json::parse(wire, 128)?;
    Ok(digest_value(&value))
}

pub fn digest_value(value: &js_json::Value) -> String {
    let mut canonical = String::new();
    js_json::stringify_sorted(value, &mut canonical);
    crate::digest::hex(&Sha256::digest(canonical.as_bytes()).into())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Employee {
    id: String,
    session_id: String,
    session_generation: u64,
    owner: Option<WorkerOwner>,
    docker_binding: Option<Binding>,
    desired_running: Option<bool>,
    on_vacation: Option<bool>,
    binding_migration: Option<Box<RawValue>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Binding {
    version: u8,
    pub(crate) operation_id: String,
    pub(crate) credential_id: String,
    pub(crate) session_id: String,
    pub(crate) session_generation: u64,
    pub(crate) container_id: String,
    pub(crate) image_id: String,
    pub(crate) original_digest: String,
    pub(crate) policy_digest: String,
}

/// Data-only binding for a continuation with a selected destination.
pub fn publication_binding(wire: &str) -> Option<String> {
    let row: Continuation<'_> = serde_json::from_str(wire).ok()?;
    let destination: Destination<'_> = serde_json::from_str(row.destination.get()).ok()?;
    serde_json::to_string(&Binding {
        version: 1,
        operation_id: row.request.operation_id,
        credential_id: row.credential_id,
        session_id: row.request.session_id,
        session_generation: row.request.session_generation,
        container_id: destination.container_id.to_owned(),
        image_id: destination.image_id.to_owned(),
        original_digest: digest(row.destination.get()).ok()?,
        policy_digest: digest(row.policy.get()).ok()?,
    })
    .ok()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Continuation<'a> {
    employee_id: String,
    owner: Option<WorkerOwner>,
    request: Request,
    credential_id: String,
    phase: Phase,
    #[serde(borrow)]
    destination: &'a RawValue,
    #[serde(borrow)]
    policy: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    operation_id: String,
    session_id: String,
    session_generation: u64,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Phase {
    IdentityReady,
    ProviderIssued,
    Ready,
    #[serde(other)]
    Unpublished,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Destination<'a> {
    container_id: &'a str,
    image_id: &'a str,
    #[serde(borrow)]
    home: Option<&'a RawValue>,
}

/// Exact correlation with a published row, also used for resource accounting.
pub struct Publication {
    employee: Employee,
    phase: Phase,
    home: Option<MountedHome>,
}

impl Publication {
    pub fn correlate(employee: &str, continuation: &str) -> Option<Self> {
        let employee: Employee = serde_json::from_str(employee).ok()?;
        let row: Continuation<'_> = serde_json::from_str(continuation).ok()?;
        if row.phase == Phase::Unpublished || !employee.matches(&row) {
            return None;
        }
        let destination: Destination<'_> = serde_json::from_str(row.destination.get()).ok()?;
        employee
            .docker_binding
            .as_ref()?
            .matches(&row, &destination)
            .then_some(Self {
                employee,
                phase: row.phase,
                home: destination
                    .home
                    .and_then(|home| serde_json::from_str(home.get()).ok())
                    .filter(MountedHome::valid),
            })
    }

    pub fn provider_ready(&self) -> bool {
        self.phase.provider_ready()
    }

    pub fn selected_worker(&self) -> Option<SelectedWorker> {
        let employee = &self.employee;
        if employee.desired_running != Some(true) || employee.on_vacation == Some(true) {
            return None;
        }
        self.primary_worker()
    }

    fn primary_worker(&self) -> Option<SelectedWorker> {
        let employee = &self.employee;
        if !self.provider_ready()
            || employee.owner.is_some()
            || employee.binding_migration.is_some()
        {
            return None;
        }
        let binding = employee.docker_binding.as_ref()?;
        let identity = WorkerBinding {
            employee_id: employee.id.clone(),
            session_id: binding.session_id.clone(),
            session_generation: binding.session_generation,
            owner: None,
            container_id: binding.container_id.clone(),
            credential_id: binding.credential_id.clone(),
        };
        identity.valid().then(|| SelectedWorker {
            identity,
            operation: binding.operation_id.clone(),
            image: binding.image_id.clone(),
            original_digest: binding.original_digest.clone(),
            policy_digest: binding.policy_digest.clone(),
            home: self.home.clone(),
        })
    }
}

impl Phase {
    fn provider_ready(&self) -> bool {
        matches!(self, Self::ProviderIssued | Self::Ready)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PlanSourceInitReadback {
    start_ticks: String,
}

/// The installed init probe emits a bounded JSON string, not a JSON number.
/// Keep its decimal spelling for exact incarnation checks and journal receipts.
pub fn plan_source_start_ticks(wire: &str) -> Option<String> {
    if wire.len() > 4096 {
        return None;
    }
    let readback: PlanSourceInitReadback = serde_json::from_str(wire).ok()?;
    let ticks = readback.start_ticks;
    valid_plan_start_ticks(&ticks).then_some(ticks)
}

pub(crate) fn valid_plan_start_ticks(ticks: &str) -> bool {
    let bytes = ticks.as_bytes();
    bytes.len() <= 20
        && bytes
            .first()
            .is_some_and(|first| matches!(first, b'1'..=b'9'))
        && bytes.iter().all(u8::is_ascii_digit)
}

impl Employee {
    fn matches(&self, row: &Continuation<'_>) -> bool {
        self.id == row.employee_id
            && self.owner == row.owner
            && self.session_id == row.request.session_id
            && self.session_generation == row.request.session_generation
    }
}

impl Binding {
    pub(crate) fn matches_published(&self, wire: &str) -> bool {
        serde_json::from_str::<Continuation<'_>>(wire).is_ok_and(|row| {
            row.phase.provider_ready()
                && serde_json::from_str(row.destination.get())
                    .is_ok_and(|destination| self.matches(&row, &destination))
        })
    }

    fn matches(&self, row: &Continuation<'_>, destination: &Destination<'_>) -> bool {
        self.version == 1
            && self.operation_id == row.request.operation_id
            && self.credential_id == row.credential_id
            && self.session_id == row.request.session_id
            && self.session_generation == row.request.session_generation
            && self.container_id == destination.container_id
            && self.image_id == destination.image_id
            && digest(row.destination.get()).is_ok_and(|value| value == self.original_digest)
            && digest(row.policy.get()).is_ok_and(|value| value == self.policy_digest)
    }
}

/// A published worker candidate. An Office transport can identify a restoring
/// candidate from its binding, and must observe its own terminal to admit it.
#[derive(PartialEq, Eq)]
pub struct SelectedWorker {
    identity: WorkerBinding,
    operation: String,
    image: String,
    original_digest: String,
    policy_digest: String,
    home: Option<MountedHome>,
}

pub struct Terminal<'a> {
    pub session_id: &'a str,
    pub owner_present: bool,
    pub container_id: Option<&'a str>,
    pub operation_id: Option<&'a str>,
    pub dispatch_held: bool,
    pub continuation_current: bool,
    pub input_held: bool,
    pub pane_exited: bool,
    pub original_preparing: bool,
    pub has_process: bool,
    pub stopped: bool,
}

impl SelectedWorker {
    pub fn binding(&self) -> &WorkerBinding {
        &self.identity
    }

    pub fn operation(&self) -> &str {
        &self.operation
    }

    pub fn image(&self) -> &str {
        &self.image
    }

    pub fn home(&self) -> Option<&MountedHome> {
        self.home.as_ref()
    }

    pub fn live(&self, terminal: &Terminal<'_>) -> bool {
        terminal.session_id == self.identity.session_id
            && !terminal.owner_present
            && terminal.container_id == Some(self.identity.container_id.as_str())
            && terminal.operation_id == Some(self.operation.as_str())
            && (!terminal.dispatch_held || terminal.continuation_current)
            && !terminal.input_held
            && !terminal.pane_exited
            && ((terminal.original_preparing && !terminal.has_process)
                || (terminal.has_process && !terminal.stopped))
    }
}
