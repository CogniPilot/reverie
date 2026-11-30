//! An update stuck at its stop across an Engine restart, over controlled
//! Engine observations; no real Docker. The original office was then started
//! again by someone else, as the owner did with `docker start`.
use super::*;
use crate::service::rollback::network_tests::fixture::Fixture;
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

fn namespace(test: &str, scenario: fn()) {
    crate::test_namespace::run(
        &format!("service::rollback::external_start::tests::{test}"),
        scenario,
    );
}
fn source_id() -> String {
    "a".repeat(64)
}
fn candidate_id() -> String {
    "b".repeat(64)
}
/// The ID of the default bridge Docker created again when it restarted.
fn bridge() -> String {
    "3".repeat(64)
}
/// The original office as it runs after a start by hand: another process,
/// on the recreated default bridge.
fn started_by_hand(f: &Fixture) -> Value {
    let mut source = f.source.clone();
    source["State"]["Running"] = json!(true);
    source["State"]["Status"] = json!("running");
    source["State"]["Pid"] = json!(std::process::id());
    source["State"]["StartedAt"] = json!("started by hand");
    source["NetworkSettings"]["Networks"]["bridge"]["NetworkID"] = json!(bridge());
    source
}
fn observe(f: &Fixture, id: &str, value: Value) {
    f.port.set(format!("/containers/{id}/json"), value);
}
/// The apply stopped the office, the Engine restarted, the automatic restore
/// was admitted and could not run, and the office was started by hand.
fn stuck(f: &Fixture) {
    f.operation.attempt("stop-attempt").unwrap();
    f.operation
        .record(
            "automatic-restore",
            &json!({"decision":"ADMITTED","cause":{"error":{"code":"DEPLOYMENT_ENGINE_REFUSED"}},"refusal":null}),
        )
        .unwrap();
    f.port.restart_engine(&bridge());
    observe(f, &source_id(), started_by_hand(f));
    f.ready_source();
    f.port.clear();
}
fn rollback(f: &Fixture) -> Result<DeploymentStatus> {
    f.service.rollback(&f.operation.plan.operation)
}
fn record(f: &Fixture, name: &str) -> Value {
    let raw = fs::read(f.operation.directory.join(format!("{name}.json"))).unwrap();
    serde_json::from_slice::<Value>(&raw).unwrap()["data"].clone()
}
/// Nothing was recorded and nothing but reads reached the Engine.
fn refused_without_effect(f: &Fixture, expected: &str, case: &str) {
    assert_eq!(rollback(f).err().unwrap().code(), expected, "{case}");
    assert!(!f.operation.exists("rollback-attempt"), "{case}");
    assert!(!f.operation.exists("restored"), "{case}");
    assert!(f.port.posts().is_empty(), "{case}");
}

#[test]
fn an_office_started_again_after_an_engine_restart_is_recorded_without_any_effect() {
    namespace(
        "an_office_started_again_after_an_engine_restart_is_recorded_without_any_effect",
        || {
            let f = Fixture::engine_bind();
            stuck(&f);
            let status = rollback(&f).unwrap();
            assert_eq!(status.stage, "RESTORED");
            assert!(f.port.posts().is_empty());
            let restored = record(&f, "restored");
            assert_eq!(restored["observedExternalStart"], true);
            assert_eq!(restored["observedPid"], std::process::id());
            assert_eq!(restored["observedStartedAt"], "started by hand");
            assert_eq!(restored["retainedCandidate"], candidate_id());
            assert_eq!(restored["dataRestored"], false);
            let latch = record(&f, "rollback-attempt");
            assert_eq!(latch["state"], "OBSERVATION_ONLY_NO_NATIVE_EFFECTS");
            // Status observes the restored office across the restart as well.
            let status = f.service.status(&f.operation.plan.operation).unwrap();
            assert_eq!(status.stage, "RESTORED");
            assert_eq!(
                status.external_start.unwrap()["observedStartedAt"],
                "started by hand"
            );
            // The automatic restore did not bring the office back.
            assert_eq!(
                status.automatic_restore.unwrap()["outcome"],
                "NOT_ATTEMPTED"
            );
            // The latch holds: a later rollback issues nothing.
            assert_eq!(
                rollback(&f).err().unwrap().code(),
                "DEPLOYMENT_ROLLBACK_ALREADY_ATTEMPTED"
            );
            assert!(f.port.posts().is_empty());
            f.close_adoption();
        },
    );
}

#[test]
fn an_office_back_without_an_engine_restart_is_recorded_the_same_way() {
    namespace(
        "an_office_back_without_an_engine_restart_is_recorded_the_same_way",
        || {
            let f = Fixture::new();
            f.operation.attempt("stop-attempt").unwrap();
            let mut source = started_by_hand(&f);
            source["NetworkSettings"]["Networks"]["bridge"]["NetworkID"] = json!("1".repeat(64));
            observe(&f, &source_id(), source);
            f.ready_source();
            f.port.clear();
            assert_eq!(rollback(&f).unwrap().stage, "RESTORED");
            assert!(f.port.posts().is_empty());
            assert_eq!(record(&f, "restored")["observedExternalStart"], true);
            f.close_adoption();
        },
    );
}

#[test]
fn a_candidate_that_ran_or_runs_is_never_recorded_as_restored() {
    namespace(
        "a_candidate_that_ran_or_runs_is_never_recorded_as_restored",
        || {
            let f = Fixture::engine_bind();
            stuck(&f);
            let created = f.service.engine.container(&candidate_id()).unwrap();
            for (status, running) in [("exited", false), ("running", true)] {
                let mut changed = created.clone();
                changed["State"]["Status"] = json!(status);
                changed["State"]["Running"] = json!(running);
                observe(&f, &candidate_id(), changed);
                f.port.clear();
                refused_without_effect(&f, "DEPLOYMENT_CANDIDATE_ALREADY_STARTED", status);
            }
            f.close_adoption();
        },
    );
}

#[test]
fn a_changed_source_bind_or_user_network_refuses_before_any_record() {
    namespace(
        "a_changed_source_bind_or_user_network_refuses_before_any_record",
        || {
            let f = Fixture::engine_bind();
            stuck(&f);
            let original = started_by_hand(&f);
            for (case, change) in [
                ("image", json!(format!("sha256:{}", "9".repeat(64)))),
                ("mounts", json!([])),
                ("config", json!({"Env":["FOREIGN=1"]})),
            ] {
                let mut source = original.clone();
                let key = match case {
                    "image" => "Image",
                    "mounts" => "Mounts",
                    _ => "Config",
                };
                source[key] = change;
                observe(&f, &source_id(), source);
                refused_without_effect(&f, "DEPLOYMENT_SOURCE_CHANGED", case);
            }
            observe(&f, &source_id(), original);
            let path = Path::new("/tmp/deployment/data");
            let mode = fs::metadata(path).unwrap().permissions();
            fs::set_permissions(path, fs::Permissions::from_mode(mode.mode() ^ 0o010)).unwrap();
            refused_without_effect(&f, "DEPLOYMENT_BIND_CHANGED", "bind");
            fs::set_permissions(path, mode).unwrap();
            let mut api =
                crate::service::rollback::network_tests::fixture::network("api", &"2".repeat(64));
            api["Internal"] = json!(true);
            f.port.set(format!("/networks/{}", "2".repeat(64)), api);
            refused_without_effect(&f, "DEPLOYMENT_NETWORK_CHANGED", "user network");
            f.close();
        },
    );
}

#[test]
fn an_office_not_ready_or_an_update_past_its_stop_is_not_recorded() {
    namespace(
        "an_office_not_ready_or_an_update_past_its_stop_is_not_recorded",
        || {
            let f = Fixture::engine_bind();
            stuck(&f);
            f.refuse_health();
            refused_without_effect(&f, "DEPLOYMENT_READINESS_UNCONFIRMED", "health");
            f.ready_source();
            for marker in ["old-rename-attempt", "start-attempt", "started", "ready"] {
                f.operation.attempt(marker).unwrap();
                f.port.clear();
                refused_without_effect(
                    &f,
                    "DEPLOYMENT_EXTERNAL_START_LIFECYCLE_UNCONFIRMED",
                    marker,
                );
                fs::remove_file(f.operation.directory.join(format!("{marker}.json"))).unwrap();
            }
            f.close_adoption();
        },
    );
}

fn model_container(running: bool) -> Value {
    json!({"Id":"9".repeat(64),"Name":"/fixture-model","Config":{"Labels":{
        "org.reverie.purpose":"office-model-v1","reverie.office.model.office":"fixture"}},
        "State":{"Running":running,"Pid":if running { 7 } else { 0 }}})
}

#[test]
fn a_running_model_container_of_the_newer_office_refuses_and_a_stopped_one_does_not() {
    namespace(
        "a_running_model_container_of_the_newer_office_refuses_and_a_stopped_one_does_not",
        || {
            let f = Fixture::gpu_office();
            stuck(&f);
            f.port.set(
                "/containers/fixture-model/json".into(),
                model_container(true),
            );
            refused_without_effect(&f, "DEPLOYMENT_MODEL_CONTAINER_RUNNING", "running");
            f.port.set(
                "/containers/fixture-model/json".into(),
                model_container(false),
            );
            assert_eq!(rollback(&f).unwrap().stage, "RESTORED");
            assert!(f.port.posts().is_empty());
            f.close_adoption();
        },
    );
}

#[test]
fn a_claim_held_by_an_update_stuck_at_its_stop_names_the_operation_to_close() {
    namespace(
        "a_claim_held_by_an_update_stuck_at_its_stop_names_the_operation_to_close",
        || {
            let f = Fixture::engine_bind();
            stuck(&f);
            let current = started_by_hand(&f);
            let error = f
                .operation
                .claim_terminal(&current, None, &f.service.engine)
                .err()
                .unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_PREDECESSOR_NOT_TERMINAL");
            let detail = error.detail().unwrap();
            assert_eq!(detail["operation"], f.operation.plan.operation);
            assert_eq!(detail["stage"], "STOP_UNCONFIRMED");
            assert_eq!(detail["closedBy"], "rollback");
            assert_eq!(rollback(&f).unwrap().stage, "RESTORED");
            // Docker's recreated default bridge is the only network difference.
            assert_eq!(
                f.operation
                    .claim_terminal(&current, None, &f.service.engine)
                    .unwrap(),
                "RESTORED"
            );
            let mut moved = current.clone();
            moved["NetworkSettings"]["Networks"]["api"]["NetworkID"] = json!("4".repeat(64));
            assert_eq!(
                f.operation
                    .claim_terminal(&moved, None, &f.service.engine)
                    .err()
                    .unwrap()
                    .code(),
                "DEPLOYMENT_NETWORK_CHANGED"
            );
            f.close_adoption();
        },
    );
}

#[test]
fn the_next_update_prepares_after_the_observed_restore() {
    namespace(
        "the_next_update_prepares_after_the_observed_restore",
        || {
            use crate::service::rollback::network_tests::fixture::{candidate, planned};
            let f = Fixture::engine_bind();
            stuck(&f);
            assert_eq!(rollback(&f).unwrap().stage, "RESTORED");
            // A new preview of the office as it runs now.
            let current = started_by_hand(&f);
            let topology = crate::networks::Topology::capture(&current, &f.service.engine).unwrap();
            let next = planned(&f.service, &current, topology, None, "d".repeat(32));
            let name = temporary_name(&next, "candidate");
            let created = "c".repeat(64);
            f.port.set(
                format!("POST /containers/create?name={name}"),
                json!({"Id":created,"Warnings":[]}),
            );
            let mut sleeping = candidate(&next);
            sleeping["Id"] = json!(created);
            observe(&f, &created, sleeping);
            f.port.clear();
            let status = f.service.prepare(&next.plan.operation).unwrap();
            assert_eq!(status.stage, "PREPARED");
            assert_eq!(
                f.port.posts(),
                vec![format!("POST /containers/create?name={name}")]
            );
            assert_eq!(f.operation.status().unwrap().stage, "SUPERSEDED");
            let claim = fs::read(
                f.service
                    .installation
                    .state
                    .join("console-deployment-active.json"),
            )
            .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&claim).unwrap()["operation"],
                next.plan.operation
            );
            f.close_adoption();
        },
    );
}

/// The bridge of an employee the running office has hired since the preview,
/// with the office as its only member, and the office joined to it.
fn joined_hire_bridge(f: &Fixture, labels: Value) -> Value {
    let name = "reverie-boxed-api-12345678111141118111111111111111";
    let id = "5".repeat(64);
    f.port.set(
        format!("/networks/{id}"),
        json!({"Id":id,"Name":name,"Driver":"bridge","Scope":"local","Ingress":false,
            "ConfigOnly":false,"Labels":labels,"Containers":{source_id():{"Name":"fixture"}}}),
    );
    let mut source = started_by_hand(f);
    source["NetworkSettings"]["Networks"][name] = json!({"NetworkID":id,"Aliases":["fixture"]});
    observe(f, &source_id(), source.clone());
    source
}

#[test]
fn an_office_that_joined_an_employee_bridge_since_the_preview_is_still_recorded() {
    namespace(
        "an_office_that_joined_an_employee_bridge_since_the_preview_is_still_recorded",
        || {
            let f = Fixture::engine_bind();
            stuck(&f);
            let foreign = json!({"reverie.boxed.employee":"12345678-1111-4111-8111-111111111111",
                "other":"label"});
            joined_hire_bridge(&f, foreign);
            refused_without_effect(&f, "DEPLOYMENT_NETWORK_CHANGED", "unverified network");
            let employee = json!({"reverie.boxed.employee":"12345678-1111-4111-8111-111111111111"});
            let current = joined_hire_bridge(&f, employee);
            assert_eq!(rollback(&f).unwrap().stage, "RESTORED");
            assert!(f.port.posts().is_empty());
            let status = f.service.status(&f.operation.plan.operation).unwrap();
            assert_eq!(status.stage, "RESTORED");
            let topology = crate::networks::Topology::capture(&current, &f.service.engine).unwrap();
            assert_eq!(
                f.operation
                    .claim_terminal(&current, Some(&topology), &f.service.engine)
                    .unwrap(),
                "RESTORED"
            );
            f.close_adoption();
        },
    );
}

const EMPLOYEE: &str = "12345678-1111-4111-8111-111111111111";
/// An employee's bridge the office was on at preview, with the laptop stopped.
fn worker_bridge(f: &Fixture, name: &str, id: &str) {
    f.port.set(
        format!("/networks/{id}"),
        json!({"Id":id,"Name":name,"Driver":"bridge","Scope":"local","Ingress":false,
            "ConfigOnly":false,"Labels":{"reverie.boxed.employee":EMPLOYEE},
            "Containers":{source_id():{"Name":"fixture"}}}),
    );
}
/// An update whose preview saw the office on an employee's bridge as well,
/// stuck at its stop and holding the claim.
fn stuck_with_worker_bridge(f: &Fixture) -> Operation {
    use crate::service::rollback::network_tests::fixture::{candidate, planned};
    let (name, id) = (
        "reverie-boxed-api-12345678111141118111111111111111",
        "6".repeat(64),
    );
    worker_bridge(f, name, &id);
    let mut previewed = f.source.clone();
    previewed["NetworkSettings"]["Networks"][name] = json!({"NetworkID":id,"Aliases":["fixture"]});
    let topology = crate::networks::Topology::capture(&previewed, &f.service.engine).unwrap();
    let operation = planned(&f.service, &previewed, topology, None, "e".repeat(32));
    operation
        .record("candidate", &json!({"id":candidate_id()}))
        .unwrap();
    operation
        .record(
            "prepared",
            &json!({"candidateId":candidate_id(),"validated":true}),
        )
        .unwrap();
    observe(f, &candidate_id(), candidate(&operation));
    fs::write(
        f.service
            .installation
            .state
            .join("console-deployment-active.json"),
        serde_json::to_vec(&json!({"operation":operation.plan.operation})).unwrap(),
    )
    .unwrap();
    operation.attempt("stop-attempt").unwrap();
    operation
}

#[test]
fn an_office_that_left_an_employee_bridge_since_the_preview_is_still_recorded() {
    namespace(
        "an_office_that_left_an_employee_bridge_since_the_preview_is_still_recorded",
        || {
            let f = Fixture::engine_bind();
            let operation = stuck_with_worker_bridge(&f);
            f.port.restart_engine(&bridge());
            // The laptop was removed, and its bridge with it.
            f.port.statuses(
                &format!("/networks/{}", "6".repeat(64)),
                vec![(404, json!({"message":"network not found"}))],
            );
            let current = started_by_hand(&f);
            observe(&f, &source_id(), current.clone());
            f.ready_source();
            let mut without_api = current.clone();
            without_api["NetworkSettings"]["Networks"]
                .as_object_mut()
                .unwrap()
                .remove("api");
            observe(&f, &source_id(), without_api);
            f.port.clear();
            // Any other network the office left still refuses.
            let refused = f.service.rollback(&operation.plan.operation).err().unwrap();
            assert_eq!(refused.code(), "DEPLOYMENT_NETWORK_CHANGED");
            assert!(!operation.exists("rollback-attempt"));
            observe(&f, &source_id(), current.clone());
            let status = f.service.rollback(&operation.plan.operation).unwrap();
            assert_eq!(status.stage, "RESTORED");
            assert!(f.port.posts().is_empty());
            let topology = crate::networks::Topology::capture(&current, &f.service.engine).unwrap();
            assert_eq!(
                operation
                    .claim_terminal(&current, Some(&topology), &f.service.engine)
                    .unwrap(),
                "RESTORED"
            );
            f.close_adoption();
        },
    );
}

#[test]
fn an_employee_bridge_joined_while_its_laptop_is_stopped_is_accepted() {
    namespace(
        "an_employee_bridge_joined_while_its_laptop_is_stopped_is_accepted",
        || {
            let f = Fixture::engine_bind();
            stuck(&f);
            // Not the bridge of a hire in progress: its laptop exists and is stopped.
            let (name, id) = ("reverie-boxed-api-12345678-bootstrap", "7".repeat(64));
            worker_bridge(&f, name, &id);
            let mut current = started_by_hand(&f);
            current["NetworkSettings"]["Networks"][name] =
                json!({"NetworkID":id,"Aliases":["fixture"]});
            observe(&f, &source_id(), current);
            assert_eq!(rollback(&f).unwrap().stage, "RESTORED");
            assert!(f.port.posts().is_empty());
            f.close_adoption();
        },
    );
}

/// The latch of a first call whose second round of checks failed.
fn latched(f: &Fixture) {
    f.operation
        .record(
            "rollback-attempt",
            &json!({"state":"OBSERVATION_ONLY_NO_NATIVE_EFFECTS","observedExternalStart":true}),
        )
        .unwrap();
}

#[test]
fn a_call_after_an_interrupted_observed_restore_checks_everything_again() {
    namespace(
        "a_call_after_an_interrupted_observed_restore_checks_everything_again",
        || {
            let f = Fixture::engine_bind();
            stuck(&f);
            latched(&f);
            let created = f.service.engine.container(&candidate_id()).unwrap();
            let mut ran = created.clone();
            ran["State"]["Status"] = json!("exited");
            observe(&f, &candidate_id(), ran);
            f.port.clear();
            assert_eq!(
                rollback(&f).err().unwrap().code(),
                "DEPLOYMENT_CANDIDATE_ALREADY_STARTED"
            );
            assert!(!f.operation.exists("restored"));
            observe(&f, &candidate_id(), created);
            assert_eq!(rollback(&f).unwrap().stage, "RESTORED");
            assert!(f.port.posts().is_empty());
            let restored = record(&f, "restored");
            assert_eq!(restored["observedExternalStart"], true);
            assert_eq!(restored["observedStartedAt"], "started by hand");
            f.close_adoption();
        },
    );
}
