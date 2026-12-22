//! Identity and capabilities projected from an authenticated caller and admitted grants.
use super::{Object, Result, Value, copy, object, string, truthy};
use crate::board_issues::BoardError;

const PLAN_PRECONDITIONS: &str = "Grant admission only. Current owned live source/target bindings, non-vacation employees, supported single-company plan/account and handoff approval are checked again by the plan action. Self runtime refresh additionally requires the unchanged current account and runtime; it grants no installation or session-creation permission.";
const GOAL_PRECONDITIONS: &str = "Canonical Goal permission only. Requires verified Goal identity, private company storage, current same-company bindings and exact CAS. It does not control provider-native goals or grant verification, terminal decisions, adoption, grants or unblocker attestations.";

pub(super) fn owner(caller: &Object) -> bool {
    caller.get("kind") == Some(&string("owner"))
}

pub(super) fn primary_identity(name: Option<Vec<u16>>) -> Object {
    let mut identity = Object::default();
    identity.set("kind", string("owner"));
    identity.set(
        "name",
        name.filter(|name| !name.is_empty())
            .map_or_else(|| string("owner"), Value::String),
    );
    identity
}

pub(super) fn identity_document(identity: Object) -> Object {
    let mut reply = Object::default();
    reply.set("identity", Value::Object(identity));
    reply
}

pub(super) fn identity(caller: &Object) -> Result<Object> {
    if owner(caller) {
        return Ok(primary_identity(match caller.get("name") {
            Some(Value::String(name)) => Some(name.clone()),
            _ => None,
        }));
    }
    if caller.get("kind") != Some(&string("agent")) {
        return Err(BoardError::unavailable());
    }
    let mut identity = Object::default();
    copy(&mut identity, caller, &["kind", "sessionId", "employeeId"]);
    let name = caller
        .get("name")
        .filter(|name| matches!(name, Value::String(_)))
        .or_else(|| caller.get("by"))
        .ok_or_else(BoardError::unavailable)?;
    identity.set("name", name.clone());
    Ok(identity)
}

pub(super) fn primary(name: Option<&Value>, at: f64, structured: bool) -> Object {
    let mut caller = Object::default();
    caller.set("kind", string("owner"));
    if let Some(name) = name {
        caller.set("name", name.clone());
    }
    let mut board = Object::default();
    for grant in ["editBoardIssues", "manageBoard", "manageDecisions"] {
        board.set(grant, Value::Bool(true));
    }
    let mut access = Object::default();
    access.set("caller", Value::Object(caller));
    access.set("boardAccess", Value::Object(board));
    access.set("checkedAt", Value::Number(at));
    access.set("structuredDecisionWrites", Value::Bool(structured));
    access
}

pub(super) fn capabilities(observation: &Object, prepared_updates: bool) -> Result<Value> {
    let caller = object(observation.get("caller"))?;
    let admitted = object(observation.get("boardAccess"))?;
    let grants = object(observation.get("grants")).ok();
    let enabled = observation.get("structuredDecisionWrites") == Some(&Value::Bool(true));
    let mut capabilities = Object::default();
    if prepared_updates {
        capabilities.set("officeUpdate", string("prepared-v1"));
    }
    copy(
        &mut capabilities,
        observation,
        &["build", "checkedAt", "cli"],
    );
    capabilities.set("identity", Value::Object(identity(caller)?));
    capabilities.set("board", board_fields(admitted, enabled));
    capabilities.set("company", company_fields(grants, owner(caller)));
    Ok(Value::Object(capabilities))
}

fn board_fields(admitted: &Object, enabled: bool) -> Value {
    let decisions = truthy(admitted.get("manageDecisions"));
    let mut board = Object::default();
    board.set("read", Value::Bool(true));
    board.set(
        "fileIssue",
        Value::Bool(truthy(admitted.get("editBoardIssues"))),
    );
    copy(
        &mut board,
        admitted,
        &["editBoardIssues", "manageBoard", "manageDecisions"],
    );
    board.set("createDecision", Value::Bool(enabled && decisions));
    board.set("clearDecision", Value::Bool(decisions));
    let reason = if enabled {
        "Current owner-selected Board permissions; absent grants retain owner-made membership compatibility. Titles and plan/recovery grants confer no Board authority."
    } else {
        "Structured decision writes are disabled; saved answers are preserved. Current Board grants still apply."
    };
    board.set("reason", string(reason));
    Value::Object(board)
}

fn company_fields(grants: Option<&Object>, owner: bool) -> Value {
    let allowed =
        |name| owner || grants.and_then(|grants| grants.get(name)) == Some(&Value::Bool(true));
    let mut company = Object::default();
    for key in [
        "manageOffice",
        "recoverEmployees",
        "managePlans",
        "manageGoals",
        "manageModels",
    ] {
        company.set(key, Value::Bool(allowed(key)));
    }
    company.set(
        "moveOwnPlan",
        Value::Bool(allowed("moveOwnPlan") || allowed("managePlans")),
    );
    company.set("goalPreconditions", string(GOAL_PRECONDITIONS));
    company.set("planPreconditions", string(PLAN_PRECONDITIONS));
    Value::Object(company)
}
