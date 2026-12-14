//! Correlate an installed worker publication with the selected employee and terminal.
use crate::{
    docker_worker_credential::{WorkerBinding, WorkerOwner},
    js_json,
};
use serde::Deserialize;
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

#[cfg(test)]
mod tests;

/// Fingerprint used by the boxed continuation journal. ECMAScript array-index
/// enumeration follows the UTF-16 sort, including in nested object values.
pub fn digest(wire: &str) -> Result<String, js_json::ParseError> {
    let value = js_json::parse(wire, 128)?;
    Ok(digest_value(&value))
}

pub(crate) fn digest_value(value: &js_json::Value) -> String {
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
    docker_binding: Binding,
    desired_running: Option<bool>,
    on_vacation: Option<bool>,
    binding_migration: Option<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Binding {
    version: u8,
    operation_id: String,
    credential_id: String,
    session_id: String,
    session_generation: u64,
    container_id: String,
    image_id: String,
    original_digest: String,
    policy_digest: String,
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
}

/// Exact correlation with a published row, also used for resource accounting.
pub struct Publication {
    employee: Employee,
    phase: Phase,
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
            .matches(&row, &destination)
            .then_some(Self {
                employee,
                phase: row.phase,
            })
    }

    pub fn provider_ready(&self) -> bool {
        matches!(self.phase, Phase::ProviderIssued | Phase::Ready)
    }

    pub fn selected_worker(&self) -> Option<SelectedWorker> {
        let employee = &self.employee;
        if !self.provider_ready()
            || employee.owner.is_some()
            || employee.desired_running != Some(true)
            || employee.on_vacation == Some(true)
            || employee.binding_migration.is_some()
        {
            return None;
        }
        let binding = &employee.docker_binding;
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
        })
    }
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
pub struct SelectedWorker {
    identity: WorkerBinding,
    operation: String,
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
