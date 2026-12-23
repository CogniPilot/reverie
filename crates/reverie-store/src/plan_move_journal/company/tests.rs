use super::*;
use crate::{boxed_worker::FreshLaunch, plan_move_journal::capacity::maximum_states};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

const ROW: &str = include_str!("../capacity/tests/legacy-row.json");
const EPOCH: &str = "80000000-0000-4000-8000-000000000008";
const RECIPE: &str = r#"{"mode":"claude","configs":{"claude":{"model":"selected"}}}"#;

fn wire(object: &Object) -> String {
    encode(&Value::Object(object.clone()))
}

fn edit<'a>(parent: &'a mut Object, key: &str) -> &'a mut Object {
    match parent.get_mut(key).unwrap() {
        Value::Object(child) => child,
        _ => unreachable!(),
    }
}

fn open(cursor: &Object) -> PlanCompanyPublication {
    PlanCompanyPublication::open(&wire(cursor)).unwrap()
}

fn fixture() -> (Object, Object) {
    fixture_with_owner(false)
}

fn fixture_with_owner(primary: bool) -> (Object, Object) {
    let row = decode(ROW, 8192).unwrap();
    let cursor = child(object(Some(&row)).unwrap(), "dockerReplacement").unwrap();
    let mut seed = child(cursor, "seed").unwrap().clone();
    if primary {
        edit(edit(&mut seed, "source"), "record").remove_named("owner");
    }
    edit(&mut seed, "target").set(
        "templateDigest",
        string(&runtime_recipe_digest(RECIPE, None).unwrap()),
    );
    seed.set("returnToOffice", Value::Bool(true));
    seed.set("forceBusy", Value::Bool(true));
    let Value::Array(mut states) =
        decode(&maximum_states(&wire(&seed), EPOCH).unwrap(), 2_000_000).unwrap()
    else {
        unreachable!();
    };
    let Value::Object(mut cursor) = states.pop().unwrap() else {
        unreachable!();
    };
    if primary {
        cursor.remove_named("handoff");
    }
    cursor.remove_named("companyPublication");
    edit(&mut cursor, "work").set("phase", string("provider-issued"));
    let template = value(child(&seed, "target").unwrap(), "templateDigest").unwrap();
    let (_, digest) = company_target_projection(child(&cursor, "work").unwrap(), template).unwrap();
    let mut marker = Object::default();
    marker.set("phase", string("issued"));
    marker.set("digest", string(&digest));
    cursor.set("companyPublication", Value::Object(marker));
    (cursor, company(child(&seed, "source").unwrap()))
}

fn company(source: &Object) -> Object {
    let record = child(source, "record").unwrap();
    let binding = child(source, "binding").unwrap();
    let mut employee = Object::default();
    employee.set("id", record.get("employeeId").unwrap().clone());
    if let Some(owner) = record.get("owner") {
        employee.set("owner", owner.clone());
    }
    for key in ["sessionId", "sessionGeneration"] {
        employee.set(key, binding.get(key).unwrap().clone());
    }
    employee.set("dockerBinding", Value::Object(binding.clone()));
    employee.set("onVacation", Value::Bool(true));
    employee.set("desiredRunning", Value::Bool(false));
    employee.set("wakeAttempts", Value::Array(vec![Value::Number(90.0)]));
    employee.set("futureField", Value::String(vec![0xd800]));
    let mut peer = Object::default();
    peer.set("id", string("e-peer"));
    let mut company = Object::default();
    company.set(
        "employees",
        Value::Array(vec![Value::Object(peer), Value::Object(employee)]),
    );
    company.set(
        "dockerEmployeeContinuations",
        Value::Array(vec![Value::Object(record.clone())]),
    );
    company
}

fn rows<'a>(company: &'a mut Object, name: &str) -> &'a mut Vec<Value> {
    match company.get_mut(name).unwrap() {
        Value::Array(rows) => rows,
        _ => unreachable!(),
    }
}

#[test]
fn publishes_only_the_original_employee_and_finishes_ready_after_a_lost_acknowledgement() {
    let (mut cursor, mut company) = fixture();
    let publication = open(&cursor);
    let patch = publication.publish(&wire(&company), RECIPE, None).unwrap();
    let (index, employee) = patch.employee.unwrap();
    assert_eq!(index, 1);
    assert_eq!(
        employee.get("futureField"),
        Some(&Value::String(vec![0xd800]))
    );
    assert_eq!(employee.get("onVacation"), Some(&Value::Bool(false)));
    assert_eq!(employee.get("desiredRunning"), Some(&Value::Bool(true)));
    assert_eq!(
        employee.get("wakeAttempts"),
        Some(&Value::Array(Vec::new()))
    );
    rows(&mut company, "employees")[index] = Value::Object(employee);
    let (continuation_index, continuation) = patch.continuation;
    rows(&mut company, "dockerEmployeeContinuations")[continuation_index] = continuation.clone();

    edit(&mut cursor, "work").set("phase", string("ready"));
    let resumed = open(&cursor);
    assert!(resumed.needs_ready(&encode(&continuation)).unwrap());
    let ready = resumed.ready(&wire(&company)).unwrap();
    assert!(ready.employee.is_none());
    assert_eq!(ready.continuation.0, continuation_index);
    assert_eq!(&ready.continuation.1, cursor.get("work").unwrap());
    assert!(!resumed.needs_ready(&encode(&ready.continuation.1)).unwrap());

    rows(&mut company, "dockerEmployeeContinuations")[continuation_index] = ready.continuation.1;
    let already_observed = resumed.ready(&wire(&company)).unwrap();
    assert!(already_observed.employee.is_none());
    assert_eq!(
        &already_observed.continuation.1,
        cursor.get("work").unwrap()
    );
}

#[test]
fn changed_source_or_occupied_destination_cannot_publish() {
    let (cursor, company) = fixture();
    let publication = open(&cursor);
    let seed = child(&cursor, "seed").unwrap();
    let session_id = child(seed, "target").unwrap().get("sessionId").unwrap();
    for (index, key, value) in [
        (0, "sessionId", session_id.clone()),
        (1, "owner", string("different-owner")),
        (1, "sessionGeneration", Value::Number(3.0)),
        (1, "onVacation", Value::Bool(false)),
    ] {
        let mut changed = company.clone();
        let Value::Object(employee) = &mut rows(&mut changed, "employees")[index] else {
            unreachable!();
        };
        employee.set(key, value);
        assert_eq!(
            publication.require_source(&wire(&changed)),
            Err(SOURCE_CHANGED)
        );
    }
    let mut duplicate = company;
    let continuations = rows(&mut duplicate, "dockerEmployeeContinuations");
    continuations.push(continuations[0].clone());
    assert_eq!(
        publication.require_source(&wire(&duplicate)),
        Err(SOURCE_CHANGED)
    );
}

#[test]
fn projects_only_the_original_target_session_and_replays_exactly() {
    let (cursor, _) = fixture();
    let publication = open(&cursor);
    let mut saved = target_session(&cursor);
    let before = r#"{"sessions":{"source":{"pid":17}},"future":"\ud800"}"#;
    let projected = publication.project_session(before, &wire(&saved)).unwrap();
    let document = decode(&projected, 4096).unwrap();
    let document = object(Some(&document)).unwrap();
    let sessions = child(document, "sessions").unwrap();
    assert_eq!(
        sessions.get("source"),
        Some(&decode(r#"{"pid":17}"#, 64).unwrap())
    );
    assert_eq!(document.get("future"), Some(&Value::String(vec![0xd800])));
    let saved_id = publication
        .saved_session_id(&Value::Object(saved.clone()))
        .unwrap()
        .to_vec();
    assert_eq!(
        sessions.get_units(&saved_id),
        Some(&Value::Object(saved.clone()))
    );
    assert_eq!(
        publication
            .project_session(&projected, &wire(&saved))
            .unwrap(),
        projected
    );

    saved.set("pid", Value::Number(17.0));
    assert_eq!(
        publication.project_session(&projected, &wire(&saved)),
        Err(SAVED_CHANGED)
    );
}

#[test]
fn does_not_project_before_a_durable_company_publication_intent() {
    let (mut cursor, _) = fixture();
    cursor.remove_named("companyPublication");
    let publication = open(&cursor);
    assert_eq!(
        publication.project_session(r#"{"sessions":{}}"#, &wire(&target_session(&cursor))),
        Err(PUBLICATION_CHANGED)
    );
}

fn target_session(cursor: &Object) -> Object {
    let work = child(cursor, "work").unwrap();
    let mut saved = Object::default();
    saved.set(
        "id",
        child(work, "request")
            .unwrap()
            .get("sessionId")
            .unwrap()
            .clone(),
    );
    if let Some(owner) = work.get("owner") {
        saved.set("owner", owner.clone());
    }
    saved
}

#[test]
fn refuses_changes_to_the_saved_session_recipe_and_original_dispatch() {
    let (mut cursor, _) = fixture();
    let publication = open(&cursor);
    let mut saved = target_session(&cursor);
    assert!(publication.require_session(&wire(&saved)).is_ok());
    saved.set("owner", string("different-owner"));
    assert!(publication.require_session(&wire(&saved)).is_err());
    assert_eq!(
        publication.require_recipe(r#"{"mode":"codex"}"#, None),
        Err(RECIPE_CHANGED)
    );
    edit(&mut cursor, "paidDispatch").set("containerId", string(&"a".repeat(64)));
    assert!(PlanCompanyPublication::open(&wire(&cursor)).is_err());
}

#[test]
fn recovery_requires_the_same_acknowledged_claude_target_before_handoff() {
    let (mut cursor, mut company) = fixture_with_owner(true);
    let patch = open(&cursor)
        .publish(&wire(&company), RECIPE, None)
        .unwrap();
    let (index, employee) = patch.employee.unwrap();
    rows(&mut company, "employees")[index] = Value::Object(employee);
    rows(&mut company, "dockerEmployeeContinuations")[patch.continuation.0] = patch.continuation.1;
    let saved = wire(&target_session(&cursor));

    let issued = TargetCompletion::open(&wire(&cursor)).unwrap();
    assert!(issued.require_held_claude(&wire(&company), &saved).is_err());
    edit(&mut cursor, "companyPublication").set("phase", string("published"));
    let published = TargetCompletion::open(&wire(&cursor)).unwrap();
    assert!(
        published
            .require_held_claude(&wire(&company), &saved)
            .is_ok()
    );
    assert!(
        published
            .require_held_claude(&wire(&company), r#"{"id":"source"}"#)
            .is_err()
    );

    for (field, value) in [
        ("desiredRunning", Value::Bool(false)),
        (
            "runtimeRecipe",
            decode(r#"{"mode":"claude","model":"other"}"#, 100).unwrap(),
        ),
    ] {
        let mut changed = company.clone();
        let Value::Object(employee) = &mut rows(&mut changed, "employees")[index] else {
            unreachable!();
        };
        employee.set(field, value);
        assert!(
            published
                .require_held_claude(&wire(&changed), &saved)
                .is_err()
        );
    }

    let continuation = &mut rows(&mut company, "dockerEmployeeContinuations")[0];
    let Value::Object(continuation) = continuation else {
        unreachable!();
    };
    continuation.set("phase", string("ready"));
    assert!(
        published
            .require_held_claude(&wire(&company), &saved)
            .is_ok()
    );
    let mut changed = company.clone();
    let Value::Object(continuation) = &mut rows(&mut changed, "dockerEmployeeContinuations")[0]
    else {
        unreachable!();
    };
    continuation.set("credentialId", string("different-credential"));
    assert!(
        published
            .require_held_claude(&wire(&changed), &saved)
            .is_err()
    );

    edit(&mut cursor, "work").set("phase", string("ready"));
    let ready = TargetCompletion::open(&wire(&cursor)).unwrap();
    assert!(ready.require_held_claude(&wire(&company), &saved).is_err());
}

struct RecoveryJournal(PathBuf);

impl RecoveryJournal {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(crate::worker_storage::instruction_temporary_name().unwrap());
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn write(&self, rows: Vec<Value>) {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(self.0.join(crate::plan_move_journal::status::FILE))
            .unwrap()
            .write_all(encode(&Value::Array(rows)).as_bytes())
            .unwrap();
    }
}

impl Drop for RecoveryJournal {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn recovery_scope_survives_the_wait_transition_and_refuses_another_active_move() {
    let (mut cursor, mut company) = fixture_with_owner(true);
    let patch = open(&cursor)
        .publish(&wire(&company), RECIPE, None)
        .unwrap();
    let (index, employee) = patch.employee.unwrap();
    rows(&mut company, "employees")[index] = Value::Object(employee);
    rows(&mut company, "dockerEmployeeContinuations")[patch.continuation.0] = patch.continuation.1;
    let mut target = target_session(&cursor);
    target.set("status", string("busy"));
    let saved = wire(&target);
    edit(&mut cursor, "companyPublication").set("phase", string("published"));
    let Value::Object(mut row) = decode(ROW, 8192).unwrap() else {
        unreachable!();
    };
    row.remove_named("owner");
    row.set("dockerReplacement", Value::Object(cursor));
    row.set("phase", string("checking"));

    let journal = RecoveryJournal::new();
    let observe = |session, company: &str| {
        held_target_scope(
            &journal.0,
            "10000000-0000-4000-8000-000000000001",
            session,
            company,
            &saved,
        )
    };
    let session = "40000000-0000-4000-8000-000000000004";
    journal.write(vec![Value::Object(row.clone())]);
    let initial = observe(session, &wire(&company)).unwrap().unwrap();
    assert!(FreshLaunch::read(&saved, session, None).is_none());
    assert!(FreshLaunch::read(&saved, session, Some(&initial)).is_some());
    assert!(
        FreshLaunch::read(
            &saved,
            "20000000-0000-4000-8000-000000000002",
            Some(&initial)
        )
        .is_none()
    );
    target.set("terminalInputHeld", Value::Bool(true));
    assert!(FreshLaunch::read(&wire(&target), session, Some(&initial)).is_none());
    target.remove_named("terminalInputHeld");
    target.set("status", string("stopped"));
    assert!(FreshLaunch::read(&wire(&target), session, Some(&initial)).is_none());
    assert!(
        observe("20000000-0000-4000-8000-000000000002", &wire(&company))
            .unwrap()
            .is_none()
    );
    let Value::Object(continuation) = &mut rows(&mut company, "dockerEmployeeContinuations")[0]
    else {
        unreachable!();
    };
    continuation.set("phase", string("ready"));
    let observed_company = wire(&company);
    assert_eq!(
        observe(session, &observed_company).unwrap(),
        Some(initial.clone())
    );
    row.set("phase", string("recovery-required"));
    journal.write(vec![Value::Object(row.clone())]);
    assert_eq!(observe(session, &observed_company).unwrap(), Some(initial));

    let mut peer = row.clone();
    peer.set("id", string("another-move"));
    journal.write(vec![Value::Object(row), Value::Object(peer)]);
    assert!(observe(session, &observed_company).is_err());
}
