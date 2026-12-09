use super::*;
use crate::service::rollback::network_tests::fixture::Fixture;

const ID: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const IMAGE: &str = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NAME: &str = "reverie-boot-check-fixture";

fn removed() -> (u16, Value) {
    (404, json!({"message":"rehearsal container removed"}))
}

fn definition() -> Value {
    body(
        &json!({"Image":IMAGE,"User":"1000:100","Entrypoint":[PROBE],
        "Env":["REVERIE_DATA=/private","REVERIE_PASSWORD=owner-fixture"],
        "HostConfig":{"Binds":["/private:/instances/default"],"NetworkMode":"host",
        "PortBindings":{"3000/tcp":[{"HostPort":"3000"}]}}}),
    )
    .unwrap()
}

fn observed(body: &Value) -> Value {
    let mut result = json!({"Id":ID,"Name":format!("/{NAME}"),"Image":body["Image"],"Config":body,
        "HostConfig":body["HostConfig"],"Mounts":[],"State":{"Running":true,"Status":"running",
        "Paused":false,"Restarting":false,"Pid":400,"StartedAt":"boot epoch","Health":{"Status":"starting"}}});
    result["HostConfig"]["Privileged"] = false.into();
    result["HostConfig"]["PidMode"] = "".into();
    result
}

#[test]
fn boot_keeps_the_image_and_user_but_builds_an_isolated_runtime() {
    let selected = definition();
    let host = &selected["HostConfig"];
    assert_eq!(selected["Image"], IMAGE);
    assert_eq!(selected["User"], "1000:100");
    assert_eq!(host["NetworkMode"], "none");
    assert_eq!(host["ReadonlyRootfs"], true);
    assert_eq!(host["CapDrop"], json!(["ALL"]));
    assert!(host["Binds"].is_null() && host["PortBindings"].is_null());
    assert!(host["Tmpfs"]["/instances/default"].is_string());
    assert!(!selected.to_string().contains("owner-fixture"));
    assert!(!selected.to_string().contains("REVERIE_DATA=/private"));
}

#[test]
fn a_running_but_unready_or_exited_candidate_cannot_pass() {
    let definition = definition();
    let mut running = observed(&definition);
    assert!(!reports_ready(&running, &definition, ID, NAME).unwrap());
    running["State"]["Health"]["Status"] = "healthy".into();
    assert!(reports_ready(&running, &definition, ID, NAME).unwrap());
    running["State"]["Paused"] = true.into();
    assert_eq!(
        reports_ready(&running, &definition, ID, NAME)
            .unwrap_err()
            .code(),
        UNREADY
    );
    running["State"]["Paused"] = false.into();
    running["State"]["Running"] = false.into();
    assert_eq!(
        reports_ready(&running, &definition, ID, NAME)
            .unwrap_err()
            .code(),
        UNREADY
    );
}

const REMOVE: &str =
    "DELETE /containers/cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc?force=1";

fn with_engine(test: &str, scenario: fn()) {
    crate::test_namespace::run(
        &format!("service::apply::boot_check::tests::{test}"),
        scenario,
    );
}

fn run(f: &Fixture, definition: &Value) -> Result<()> {
    f.service.boot_check_named(&f.operation, NAME, definition)
}

#[test]
fn a_lost_create_is_observed_and_cleaned_without_another_create_or_start() {
    with_engine(
        "a_lost_create_is_observed_and_cleaned_without_another_create_or_start",
        || {
            let f = Fixture::boot_rehearsal();
            let (name, definition) = boot_definition(&f.operation).unwrap();
            let boot = || f.service.boot_check_named(&f.operation, &name, &definition);
            let create = format!("POST /containers/create?name={name}");
            f.port.lose(&create);
            assert!(boot().unwrap_err().outcome_unknown());

            f.port.absent(&name);
            assert_eq!(boot().unwrap_err().code(), UNSETTLED);
            assert_eq!(
                f.service.status(&f.operation.plan.operation).unwrap().stage,
                "BOOT_REHEARSAL_UNSETTLED"
            );
            assert_eq!(
                f.service
                    .apply(&f.operation.plan.operation)
                    .map(|_| ())
                    .unwrap_err()
                    .code(),
                UNSETTLED
            );
            assert_eq!(
                f.service
                    .activate_retained(&f.operation.plan.operation)
                    .map(|_| ())
                    .unwrap_err()
                    .code(),
                UNSETTLED
            );
            assert_eq!(
                f.service
                    .rollback(&f.operation.plan.operation)
                    .map(|_| ())
                    .unwrap_err()
                    .code(),
                UNSETTLED
            );

            let mut current = observed(&definition);
            current["Name"] = json!(format!("/{name}"));
            f.port
                .set(format!("/containers/{name}/json"), current.clone());
            f.port.replies(ID, vec![(200, current), removed()]);
            f.port.set(REMOVE.to_owned(), Value::Null);
            f.ready_source();
            let status = f.service.rollback(&f.operation.plan.operation).unwrap();
            assert_eq!(status.stage, "RESTORED");
            assert!(f.operation.boot_check_closed().unwrap());
            assert!(!f.operation.boot_rehearsed().unwrap());
            let operation = &f.operation.plan.operation;
            for result in [
                f.service.apply(operation),
                f.service.apply_without_backup_before(
                    operation,
                    Instant::now() + Duration::from_secs(5),
                ),
                f.service.activate_retained(operation),
            ] {
                assert_eq!(
                    result.map(|_| ()).unwrap_err().code(),
                    "DEPLOYMENT_SWAP_ALREADY_ATTEMPTED"
                );
            }
            assert_eq!(f.port.posts(), [create]);
            assert!(f.port.calls().contains(&REMOVE.to_owned()));
            assert!(!f.operation.exists("stop-attempt"));
            f.close_adoption();
        },
    );
}

#[test]
fn interrupted_prestop_rollback_rechecks_the_untouched_candidate() {
    with_engine(
        "interrupted_prestop_rollback_rechecks_the_untouched_candidate",
        || {
            let f = Fixture::boot_rehearsal();
            let operation = &f.operation;
            operation.record("boot-created", &json!({"id":ID})).unwrap();
            operation.record("boot-closed", &json!({"id":ID})).unwrap();
            let candidate = operation.candidate().unwrap();
            let original = f.service.engine.container(&candidate).unwrap();
            let mut started = original.clone();
            started["State"]["Status"] = "exited".into();
            operation
                .record(
                    "prestop-rollback",
                    &json!({"source":f.source["Id"],"candidate":candidate}),
                )
                .unwrap();
            operation.attempt("rollback-attempt").unwrap();
            f.port.set(format!("/containers/{candidate}/json"), started);
            assert_eq!(
                f.service
                    .rollback(&operation.plan.operation)
                    .map(|_| ())
                    .unwrap_err()
                    .code(),
                "DEPLOYMENT_CANDIDATE_NOT_SLEEPING"
            );
            assert!(!operation.exists("restored"));
            assert!(f.port.posts().is_empty());
            f.close();
        },
    );
}

fn configure_create(f: &Fixture, definition: &Value) -> Value {
    f.port.set(
        format!("POST /containers/create?name={NAME}"),
        json!({"Id":ID}),
    );
    let mut sleeping = observed(definition);
    sleeping["State"]["Running"] = false.into();
    sleeping["State"]["Status"] = "created".into();
    sleeping
}

#[test]
fn a_lost_start_is_never_reissued_and_a_refused_custody_check_cannot_remove() {
    with_engine(
        "a_lost_start_is_never_reissued_and_a_refused_custody_check_cannot_remove",
        || {
            let f = Fixture::new();
            let definition = definition();
            let sleeping = configure_create(&f, &definition);
            let start = format!("POST /containers/{ID}/start");
            let mut unqualified = sleeping.clone();
            unqualified["Mounts"] =
                json!([{"Type":"bind","Destination":"/foreign","Source":"/foreign","RW":true}]);
            f.port.set_sequence(
                format!("/containers/{ID}/json"),
                vec![sleeping.clone(), unqualified],
            );
            f.port.lose(&start);
            assert!(run(&f, &definition).unwrap_err().outcome_unknown());
            assert!(!f.port.calls().contains(&REMOVE.to_owned()));
            f.port
                .set(format!("/containers/{NAME}/json"), sleeping.clone());
            f.port.replies(ID, vec![(200, sleeping), removed()]);
            f.port.set(REMOVE.to_owned(), Value::Null);
            assert_eq!(run(&f, &definition).unwrap_err().code(), INTERRUPTED);
            assert_eq!(
                f.port.posts().iter().filter(|call| **call == start).count(),
                1
            );
            assert!(!f.operation.exists("stop-attempt"));
            f.close();
        },
    );
}

#[test]
fn a_lost_remove_can_be_settled_by_exact_absence_after_readiness() {
    with_engine(
        "a_lost_remove_can_be_settled_by_exact_absence_after_readiness",
        || {
            let f = Fixture::new();
            let definition = definition();
            let sleeping = configure_create(&f, &definition);
            let mut healthy = observed(&definition);
            healthy["State"]["Health"]["Status"] = "healthy".into();
            f.port
                .set_sequence(format!("/containers/{ID}/json"), vec![sleeping, healthy]);
            f.port
                .set(format!("POST /containers/{ID}/start"), Value::Null);
            f.port.set(
                format!("/containers/{ID}/top?ps_args=-eo%20pid,ppid,comm"),
                json!({"Processes":[["1","0","reverie-front"],["2","1","node"]]}),
            );
            f.port.lose(REMOVE);
            assert!(run(&f, &definition).unwrap_err().outcome_unknown());
            assert!(f.operation.exists("boot-ready"));
            assert!(!f.operation.boot_rehearsed().unwrap());
            f.port.absent(NAME);
            f.port.absent(ID);
            run(&f, &definition).unwrap();
            assert!(f.operation.boot_rehearsed().unwrap());
            assert_eq!(
                f.port
                    .calls()
                    .iter()
                    .filter(|call| call.as_str() == REMOVE)
                    .count(),
                1
            );
            assert!(!f.operation.exists("stop-attempt"));
            f.close();
        },
    );
}

#[test]
fn a_new_process_epoch_after_the_front_check_refuses_readiness() {
    with_engine(
        "a_new_process_epoch_after_the_front_check_refuses_readiness",
        || {
            let f = Fixture::new();
            let definition = definition();
            let sleeping = configure_create(&f, &definition);
            let mut ready = observed(&definition);
            ready["State"]["Health"]["Status"] = "healthy".into();
            let mut replaced = ready.clone();
            replaced["State"]["StartedAt"] = "different epoch".into();
            f.port.replies(
                ID,
                vec![
                    (200, sleeping),
                    (200, ready),
                    (200, replaced.clone()),
                    (200, replaced),
                    removed(),
                ],
            );
            f.port
                .set(format!("POST /containers/{ID}/start"), Value::Null);
            f.port.set(
                format!("/containers/{ID}/top?ps_args=-eo%20pid,ppid,comm"),
                json!({"Processes":[["1","0","reverie-front"],["2","1","node"]]}),
            );
            f.port.set(REMOVE.to_owned(), Value::Null);
            assert_eq!(run(&f, &definition).unwrap_err().code(), BOUNDARY);
            assert!(!f.operation.exists("boot-ready"));
            assert!(!f.operation.exists("stop-attempt"));
            f.close();
        },
    );
}

#[test]
fn a_healthy_status_with_an_extra_bind_or_network_is_refused() {
    let definition = definition();
    let mut changed = observed(&definition);
    changed["State"]["Health"]["Status"] = "healthy".into();
    changed["Mounts"] =
        json!([{"Type":"bind","Destination":"/secret","Source":"/host/secret","RW":true}]);
    assert_eq!(
        reports_ready(&changed, &definition, ID, NAME)
            .unwrap_err()
            .code(),
        BOUNDARY
    );
    changed["Mounts"] = json!([]);
    changed["NetworkSettings"]["Networks"] = json!({"bridge":{}});
    assert_eq!(
        reports_ready(&changed, &definition, ID, NAME)
            .unwrap_err()
            .code(),
        BOUNDARY
    );
}
