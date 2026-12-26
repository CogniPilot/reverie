//! Scope-bound, read-only status after the Office has acquired its data-root lease.
use super::{
    docker::has_completed_target,
    document,
    owner_abandonment::{abandonable, closed_abandonment},
    parse_entries,
    startup::inspect_adoption,
};
use crate::{
    StoreError, StoreFault,
    error::{Result, need},
    terminal_receipts::InputOwner,
};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::plan_move::{
    Phase,
    activity::Activity,
    startup,
    view::{DockerObservation, Observation},
};
use std::{collections::HashSet, path::Path};

pub(super) const FILE: &str = "plan-moves.json";
const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);
const PUBLIC_TEXT: [(&str, usize); 8] = [
    ("id", 100),
    ("employeeId", 100),
    ("name", 100),
    ("oldSession", 100),
    ("fromAccount", 100),
    ("toAccount", 100),
    ("newSession", 100),
    ("error", 4000),
];

/// Check the durable move before an independent repair acts on the installed worker.
pub(crate) fn holds_worker(root: &Path, employee: &str) -> Result<bool> {
    let file = root.join(FILE);
    let Some(wire) = super::read_installed(&file)? else {
        return Ok(false);
    };
    let rows = parse_entries(std::str::from_utf8(&wire).map_err(|_| INVALID)?)?;
    let employee: Vec<_> = employee.encode_utf16().collect();
    for row in &rows {
        let row = object(Some(row)).ok_or(INVALID)?;
        if text(row, "employeeId", 1, 100)? != employee {
            continue;
        }
        let id = text(row, "id", 1, 100)?;
        let phase_name = String::from_utf16(text(row, "phase", 1, 17)?).map_err(|_| INVALID)?;
        let phase = phase_name.parse().map_err(|_| INVALID)?;
        if !matches!(phase, Phase::Completed | Phase::Failed) {
            return Ok(true);
        }
        let (phase, _) = cold_phase(&file, row, id, phase)?;
        if !matches!(phase, Phase::Completed | Phase::Failed) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Use the same root reservation as the running Office. Raw journal rows and
/// private execution evidence are never returned to a caller.
pub fn primary_owner(
    root: &Path,
    owner: &InputOwner,
    id: Option<&str>,
    activity: &Activity,
    boxed: bool,
) -> Result<Option<String>> {
    let directory = owner.directory_for(root)?;
    let file = root.join(FILE);
    let disk = document(FILE, "plan-moves.json.lock").load(directory)?;
    let rows = match disk.existing() {
        Some(bytes) => parse_entries(std::str::from_utf8(bytes).map_err(|_| INVALID)?)?,
        None => Vec::new(),
    };
    let mut visible = Vec::new();
    let mut seen = HashSet::new();
    let wanted = id.map(|id| id.encode_utf16().collect::<Vec<_>>());
    for row in &rows {
        let row = object(Some(row)).ok_or(INVALID)?;
        let key = text(row, "id", 1, 100)?;
        need(seen.insert(key), StoreFault::PrivateFile)?;
        if let Some(value) = row.get("owner") {
            need(
                matches!(value, Value::String(name) if name.len() <= 200),
                StoreFault::PrivateFile,
            )?;
            continue;
        }
        if wanted.as_deref().is_none_or(|id| id == key) {
            let mut view = project(&file, row, key)?;
            if may_offer_abandon(row, &view, key, activity, boxed) {
                view.set("allowedActions", Value::Array(vec![string("abandon")]));
            }
            visible.push(Value::Object(view));
        }
    }
    owner.check(root)?;
    if id.is_some() {
        return Ok(visible.pop().map(|value| encode(&value)));
    }
    visible.reverse();
    Ok(Some(encode(&Value::Array(visible))))
}

fn may_offer_abandon(
    row: &Object,
    view: &Object,
    key: &[u16],
    activity: &Activity,
    boxed: bool,
) -> bool {
    let Some(cursor) = object(row.get("dockerReplacement")) else {
        return false;
    };
    let Ok(id) = String::from_utf16(key) else {
        return false;
    };
    let has_candidate =
        object(cursor.get("work")).is_some_and(|work| work.get("destination").is_some());
    is_text(view, "phase", "recovery-required")
        && !is_text(row, "phase", "completed")
        && abandonable(row)
        && (!has_candidate || boxed)
        && !activity.busy(&id)
        && reverie_contracts::plan_move_status::valid_id(&id)
}

pub(super) fn project(file: &Path, row: &Object, id: &[u16]) -> Result<Object> {
    let mut view = Object::default();
    for (key, limit) in PUBLIC_TEXT {
        let optional = matches!(key, "error" | "newSession");
        if !optional || row.get(key).is_some() {
            let minimum = usize::from(!matches!(key, "error" | "name"));
            view.set(key, Value::String(text(row, key, minimum, limit)?.to_vec()));
        }
    }
    let Some(Value::Number(at)) = row.get("at") else {
        return Err(INVALID);
    };
    need(at.is_finite() && *at >= 0.0, StoreFault::PrivateFile)?;
    view.set("at", Value::Number(*at));
    let phase_name = String::from_utf16(text(row, "phase", 1, 17)?).map_err(|_| INVALID)?;
    let phase: Phase = phase_name.parse().map_err(|_| INVALID)?;
    let (cold, reason) = cold_phase(file, row, id, phase)?;
    view.set("phase", string(cold.as_str()));
    if let Some(reason) = reason.filter(|_| view.get("error").is_none()) {
        view.set("error", string(reason));
    }
    if let Some(cursor) = row.get("dockerReplacement") {
        let cursor = object(Some(cursor)).ok_or(INVALID)?;
        validate_binding(row, cursor)?;
        add_docker_status(&mut view, cursor, phase, cold)?;
    }
    if let Some(receipt) = closed_abandonment(row, phase)? {
        view.set("dockerAbandonment", Value::Object(receipt.clone()));
    }
    Ok(view)
}

pub(super) fn cold_phase(
    file: &Path,
    row: &Object,
    id: &[u16],
    phase: Phase,
) -> Result<(Phase, Option<&'static str>)> {
    let recovery = row.get("recoveryAction").is_some() || row.get("recoveredAt").is_some();
    if recovery {
        need(
            matches!(phase, Phase::Completed | Phase::RecoveryRequired)
                && is_text(row, "recoveryAction", "adopt-existing")
                && matches!(row.get("recoveredAt"), Some(Value::Number(at)) if at.is_finite() && *at >= 0.0)
                && row.get("sourceCleanupVerified") == Some(&Value::Bool(true))
                && row.get("sourceStopRequested") == Some(&Value::Bool(true))
                && row.get("newSession").is_some(),
            StoreFault::PrivateFile,
        )?;
    }
    let resource = row.get("resourceIntent");
    if let Some(intent) = resource {
        need(object(Some(intent)).is_some(), StoreFault::PrivateFile)?;
    }
    let unverified_adoption = phase == Phase::Completed
        && recovery
        && resource.is_none()
        && !inspect_adoption(file, row, id).map_err(|_| INVALID)?;
    let observed = startup::persisted(phase, resource.is_some(), unverified_adoption);
    let state = if observed.reason.is_some() {
        observed
    } else {
        startup::restarted(observed.phase, resource.is_some())
    };
    Ok((state.phase, state.reason))
}

pub(super) fn validate_binding(row: &Object, cursor: &Object) -> Result<()> {
    let seed = object(cursor.get("seed")).ok_or(INVALID)?;
    let source = object(seed.get("source")).ok_or(INVALID)?;
    let record = object(source.get("record")).ok_or(INVALID)?;
    let binding = object(source.get("binding")).ok_or(INVALID)?;
    let target = object(seed.get("target")).ok_or(INVALID)?;
    need(
        seed.get("moveId") == row.get("id")
            && record.get("employeeId") == row.get("employeeId")
            && record.get("owner") == row.get("owner")
            && binding.get("sessionId") == row.get("oldSession")
            && target.get("accountId") == row.get("toAccount")
            && target.get("sessionId").is_some()
            && target.get("sessionId") == row.get("newSession")
            && seed.get("requestDigest").is_some()
            && seed.get("requestDigest") == row.get("requestDigest")
            && row.get("resourceIntent").is_none()
            && row.get("purpose").is_none(),
        StoreFault::PrivateFile,
    )
}

fn add_docker_status(view: &mut Object, cursor: &Object, phase: Phase, cold: Phase) -> Result<()> {
    let publication = object(cursor.get("companyPublication"));
    let handoff = object(cursor.get("handoff"));
    if phase == Phase::Completed {
        need(has_completed_target(cursor), StoreFault::PrivateFile)?;
    }
    let state = Observation {
        phase: cold,
        in_flight: false,
        resource_intent: false,
        adopting_existing: false,
        docker: Some(DockerObservation {
            company_published: publication.is_some(),
            handoff_submitted: handoff.map(|handoff| is_text(handoff, "phase", "submitted")),
            retirement_pending: false,
            can_abandon: false,
        }),
    }
    .project();
    view.set("backend", string("docker"));
    view.set("allowedActions", Value::Array(Vec::new()));
    if let Some(handoff) = state.docker.and_then(|view| view.handoff_state) {
        view.set("handoffState", string(handoff));
    }
    Ok(())
}

pub(super) fn object(value: Option<&Value>) -> Option<&Object> {
    match value {
        Some(Value::Object(value)) => Some(value),
        _ => None,
    }
}

pub(super) fn text<'a>(
    row: &'a Object,
    key: &str,
    minimum: usize,
    maximum: usize,
) -> Result<&'a [u16]> {
    match row.get(key) {
        Some(Value::String(value)) if (minimum..=maximum).contains(&value.len()) => Ok(value),
        _ => Err(INVALID),
    }
}

pub(super) fn is_text(row: &Object, key: &str, expected: &str) -> bool {
    matches!(row.get(key), Some(Value::String(value)) if value.iter().copied().eq(expected.encode_utf16()))
}

fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

pub(super) fn encode(value: &Value) -> String {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    wire
}

#[cfg(test)]
mod tests;
