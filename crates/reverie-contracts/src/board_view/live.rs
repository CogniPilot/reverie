//! Live Board fields from the current terminal, company and provider observations.
use super::{Object, Result, Value, access, array, copy, decode_object, object, string, truthy};
use crate::{
    board_attention::RoomObservation,
    board_issues::{BoardError, projection::Projection},
};

pub(super) fn observe_coordinators(
    observation: &mut Object,
    rooms: &[RoomObservation],
) -> Result<()> {
    let Some(Value::Array(employees)) = observation.get_mut("employees") else {
        return Err(BoardError::unavailable());
    };
    for employee in employees {
        let Value::Object(employee) = employee else {
            return Err(BoardError::unavailable());
        };
        let session = match employee.get("sessionId") {
            Some(Value::String(session)) => String::from_utf16(session).ok(),
            _ => None,
        };
        let coordinator =
            session.is_some_and(|session| rooms.iter().any(|room| room.coordinates(&session)));
        employee.set("coordinator", Value::Bool(coordinator));
    }
    Ok(())
}

pub(super) fn compose(
    observation: &Object,
    access: &Object,
    room_projection: &str,
    projection: &Projection,
    roster: &[Value],
    prepared_updates: bool,
) -> Result<Object> {
    let mut room = decode_object(room_projection)?;
    let mut live = Object::default();
    live.set("rev", Value::Number(projection.rev as f64));
    for key in ["polls", "pins", "pollNotes"] {
        live.set(
            key,
            room.remove_named(key).ok_or_else(BoardError::unavailable)?,
        );
    }
    copy(&mut live, observation, &["timeZone", "ownerName"]);
    for (key, field) in [
        ("built", "checkedAt"),
        ("structuredDecisionWrites", "structuredDecisionWrites"),
    ] {
        live.set(
            key,
            access
                .get(field)
                .ok_or_else(BoardError::unavailable)?
                .clone(),
        );
    }
    live.set("roster", roster_rows(roster, &projection.assignments)?);
    live.set(
        "capabilities",
        access::capabilities(access, prepared_updates)?,
    );
    live.set("planBurn", plans(observation)?);
    Ok(live)
}

fn roster_rows(employees: &[Value], assignments: &Object) -> Result<Value> {
    employees
        .iter()
        .map(|row| roster_row(object(Some(row))?, assignments))
        .collect::<Result<Vec<_>>>()
        .map(Value::Array)
}

fn roster_row(employee: &Object, assignments: &Object) -> Result<Value> {
    let Some(Value::String(id)) = employee.get("id") else {
        return Err(BoardError::unavailable());
    };
    let assignment = object(assignments.get_units(id))?;
    let session = object(employee.get("terminal")).ok();
    let alive = session.is_some_and(|session| session.get("pid") != Some(&Value::Null));
    let state = match (
        alive,
        session.is_some_and(|session| truthy(session.get("isWorking"))),
    ) {
        (false, _) => "gone",
        (true, true) => "running",
        (true, false) => "idle",
    };
    let held = session.is_some_and(|session| {
        ["terminalInputHeld", "viewerInputHeld", "providerInputHeld"]
            .iter()
            .any(|key| truthy(session.get(key)))
    });
    let mut row = Object::default();
    copy(
        &mut row,
        employee,
        &[
            "id",
            "name",
            "icon",
            "avatar",
            "position",
            "sessionId",
            "coordinator",
        ],
    );
    row.set("state", string(state));
    if let Some(session) = session {
        copy(&mut row, session, &["lastOutputAt"]);
    }
    row.set("inputHeld", Value::Bool(alive && held));
    row.set(
        "onVacation",
        Value::Bool(truthy(employee.get("onVacation"))),
    );
    copy(&mut row, assignment, &["activeCards"]);
    let mut summary = Object::default();
    copy(&mut summary, assignment, &["waiting", "deferred", "next"]);
    row.set("assignmentSummary", Value::Object(summary));
    Ok(Value::Object(row))
}

fn plans(observation: &Object) -> Result<Value> {
    if observation.get("maySeePlans") != Some(&Value::Bool(true)) {
        return Ok(Value::Null);
    }
    let Some(source) = observation.get("plans") else {
        return Ok(Value::Null);
    };
    let source = object(Some(source))?;
    let notes = object(source.get("notes"))?;
    let points = object(source.get("points"))?;
    array(source.get("accounts"))?
        .iter()
        .map(|row| plan_row(object(Some(row))?, notes, points))
        .collect::<Result<Vec<_>>>()
        .map(Value::Array)
}

fn plan_row(row: &Object, notes: &Object, points: &Object) -> Result<Value> {
    let (Some(Value::String(id)), Some(Value::String(label))) = (row.get("id"), row.get("label"))
    else {
        return Err(BoardError::unavailable());
    };
    let pace = object(row.get("pace"))?;
    let mut plan = Object::default();
    copy(
        &mut plan,
        row,
        &[
            "id",
            "profileId",
            "provider",
            "isDefault",
            "signedIn",
            "authState",
            "usageError",
            "label",
        ],
    );
    for field in ["historyError", "historyStatus", "agentBurn"] {
        plan.set(field, row.get(field).cloned().unwrap_or(Value::Null));
    }
    plan.set("name", Value::String(label.clone()));
    let who = match notes.get_units(label) {
        Some(Value::Object(note)) => note.get("who").filter(|who| **who != Value::Null).cloned(),
        _ => None,
    };
    plan.set("who", who.unwrap_or_else(|| string("")));
    plan.set("fiveHour", five_hour(row, pace));
    copy(
        &mut plan,
        pace,
        &[
            "weekStart",
            "burnBasis",
            "remainingPct",
            "hoursToReset",
            "sustainablePctPerHour",
        ],
    );
    for (key, source) in [
        ("used", "weekly"),
        ("rate", "burnPerHour"),
        ("proj", "projected"),
        ("reset", "weekReset"),
        ("runsOut", "runsOutAt"),
    ] {
        if let Some(value) = pace.get(source) {
            plan.set(key, value.clone());
        }
    }
    if let Some(updated) = row.get("updatedAt") {
        plan.set("at", updated.clone());
    }
    plan.set("banked", banked(row));
    plan.set(
        "points",
        points
            .get_units(id)
            .filter(|value| **value != Value::Null)
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    );
    Ok(Value::Object(plan))
}

fn five_hour(row: &Object, pace: &Object) -> Value {
    let mut value = Object::default();
    value.set("used", pace.get("fiveHour").cloned().unwrap_or(Value::Null));
    value.set(
        "reset",
        pace.get("fiveHourReset").cloned().unwrap_or(Value::Null),
    );
    value.set("asOf", row.get("usageAsOf").cloned().unwrap_or(Value::Null));
    value.set(
        "stale",
        Value::Bool(row.get("usageStale") == Some(&Value::Bool(true))),
    );
    Value::Object(value)
}

fn banked(row: &Object) -> Value {
    let Ok(banked) = object(row.get("bankedResets")) else {
        return Value::Null;
    };
    let mut value = Object::default();
    if let Some(count) = banked.get("availableCount") {
        value.set("count", count.clone());
    }
    if let Some(expires) = banked.get("earliestExpiresAt") {
        value.set("expiresAt", expires.clone());
    }
    Value::Object(value)
}
