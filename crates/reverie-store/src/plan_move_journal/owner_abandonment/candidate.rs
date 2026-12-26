use super::{INVALID, SavedMove, cursor, decoded, encode, is_text, object};
use crate::{
    error::{Result, need},
    owner_account::office_identity::read_company,
    terminal_receipts::InputOwner,
};
use reverie_contracts::{
    boxed_provider::{MountedHome, Namespace, Probe},
    docker_worker_credential::WorkerBinding,
    docker_worker_source::StockProvider,
    js_json::{self, Object, Value},
    worker_image_switch::WorkerImageId,
};
use reverie_core::ids::{ContainerId, NativeOperationId, ProfileSessionId};
use serde::Deserialize;
use std::path::Path;

pub struct CandidateTarget {
    pub binding: WorkerBinding,
    pub deployment: String,
    pub image: WorkerImageId,
    pub home: MountedHome,
    pub probe: Probe,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Work {
    employee_id: String,
    credential_id: String,
    request: Request,
    destination: Destination,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    operation_id: String,
    session_id: String,
    session_generation: u64,
    expected_destination_image_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Destination {
    employee_id: String,
    session_id: String,
    image_id: String,
    container_id: String,
    deployment: String,
    home: MountedHome,
}

impl SavedMove {
    pub fn candidate(&self) -> Result<Option<CandidateTarget>> {
        let Some(cursor) = cursor(&self.row)? else {
            return Ok(None);
        };
        let Some(work) = cursor.get("work") else {
            return Ok(None);
        };
        let work = object(Some(work)).ok_or(INVALID)?;
        if work.get("destination").is_none() {
            return Ok(None);
        }
        let provenance = object(work.get("planReplacement")).ok_or(INVALID)?;
        let state = serde_json::from_str::<Work>(&encode(&Value::Object(work.clone())))
            .map_err(|_| INVALID)?;
        checked_target(self, cursor, provenance, state).map(Some)
    }
}

fn checked_target(
    saved: &SavedMove,
    cursor: &Object,
    provenance: &Object,
    work: Work,
) -> Result<CandidateTarget> {
    let seed = object(cursor.get("seed")).ok_or(INVALID)?;
    let target = object(seed.get("target")).ok_or(INVALID)?;
    let source = object(seed.get("source")).ok_or(INVALID)?;
    let binding = object(source.get("binding")).ok_or(INVALID)?;
    let current = work.destination;
    need(
        work.employee_id == saved.key.employee
            && current.employee_id == saved.key.employee
            && work.request.session_id == current.session_id
            && is_text(target, "sessionId", &current.session_id)
            && !is_text(binding, "containerId", &current.container_id)
            && is_text(provenance, "moveId", &saved.key.id)
            && work.request.expected_destination_image_id == current.image_id
            && current.home.valid(),
        crate::StoreFault::PrivateFile,
    )?;
    let binding = WorkerBinding {
        employee_id: work.employee_id,
        session_id: work.request.session_id,
        session_generation: work.request.session_generation,
        container_id: current.container_id,
        credential_id: work.credential_id,
        owner: None,
    };
    need(binding.valid(), crate::StoreFault::PrivateFile)?;
    Ok(CandidateTarget {
        probe: probe(provenance, &binding.session_id, &work.request.operation_id)?,
        binding,
        deployment: current.deployment,
        image: WorkerImageId::parse(&current.image_id).map_err(|_| INVALID)?,
        home: current.home,
    })
}

fn probe(provenance: &Object, session: &str, operation: &str) -> Result<Probe> {
    let account = object(provenance.get("account")).ok_or(INVALID)?;
    let provider = match decoded(account, "provider", 16)?.as_str() {
        "anthropic" => StockProvider::Claude,
        "openai" => StockProvider::Codex,
        _ => return Err(INVALID),
    };
    let namespace = provenance
        .get("runtimeNamespace")
        .map(|_| decoded(provenance, "runtimeNamespace", 32))
        .transpose()?;
    Ok(Probe {
        session: ProfileSessionId::parse(session).map_err(|_| INVALID)?,
        operation: NativeOperationId::parse(operation).map_err(|_| INVALID)?,
        hooks: provider.hooks(),
        namespace: Namespace::parse(namespace.as_deref()).map_err(|_| INVALID)?,
    })
}

/// Re-read the currently recorded destination immediately before a candidate
/// stop. Unknown custody and ambiguous company entries give no stop authority.
pub fn recorded_container(
    root: &Path,
    owner: &InputOwner,
    employee: &str,
) -> Result<Option<ContainerId>> {
    owner.check(root)?;
    let wire: Box<serde_json::value::RawValue> = read_company(root)?.ok_or(INVALID)?;
    let value = js_json::parse_unique(wire.get(), 128).map_err(|_| INVALID)?;
    let company = object(Some(&value)).ok_or(INVALID)?;
    let result = recorded(company, employee)?;
    owner.check(root)?;
    Ok(result)
}

fn recorded(company: &Object, employee: &str) -> Result<Option<ContainerId>> {
    let continuation = recorded_in(
        company,
        "dockerEmployeeContinuations",
        "employeeId",
        employee,
        "destination",
    )?;
    let binding = recorded_in(company, "employees", "id", employee, "dockerBinding")?;
    if let (Some(continuation), Some(binding)) = (&continuation, &binding) {
        need(continuation == binding, crate::StoreFault::Changed)?;
    }
    Ok(continuation.or(binding))
}

fn recorded_in(
    company: &Object,
    list: &str,
    person_key: &str,
    employee: &str,
    pointer: &str,
) -> Result<Option<ContainerId>> {
    let rows = match company.get(list) {
        Some(Value::Array(rows)) => rows,
        None => return Ok(None),
        _ => return Err(INVALID),
    };
    let mut matched = None;
    for value in rows {
        let row = object(Some(value)).ok_or(INVALID)?;
        if is_text(row, person_key, employee) {
            need(
                matched.replace(row).is_none(),
                crate::StoreFault::PrivateFile,
            )?;
        }
    }
    let Some(destination) = matched.and_then(|row| row.get(pointer)) else {
        return Ok(None);
    };
    let id = decoded(object(Some(destination)).ok_or(INVALID)?, "containerId", 64)?;
    ContainerId::parse(&id).map(Some).map_err(|_| INVALID)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_published_employee_binding_excludes_the_candidate_even_before_continuation_catches_up() {
        let id = "a".repeat(64);
        let valid = json!({"employees":[{"id":"employee","dockerBinding":{"containerId":id}}]});
        let value = js_json::parse_unique(&valid.to_string(), 32).unwrap();
        let recorded = recorded(object(Some(&value)).unwrap(), "employee")
            .unwrap()
            .unwrap();
        assert_eq!(recorded.as_str(), id);
        let drift = json!({
            "employees":[{"id":"employee","dockerBinding":{"containerId":id}}],
            "dockerEmployeeContinuations":[{"employeeId":"employee","destination":{"containerId":"b".repeat(64)}}]
        });
        let value = js_json::parse_unique(&drift.to_string(), 32).unwrap();
        assert!(super::recorded(object(Some(&value)).unwrap(), "employee").is_err());
    }
}
