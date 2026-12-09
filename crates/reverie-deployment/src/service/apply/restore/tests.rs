//! Actual service and transport over controlled Engine observations; no real
//! Docker. Each case leaves the original console where a failed apply would.
use super::*;
use crate::service::rollback::network_tests::fixture::{Fixture, image};

fn namespace(test: &str, scenario: fn()) {
    crate::test_namespace::run(&format!("service::apply::restore::tests::{test}"), scenario);
}
fn source_id() -> String {
    "a".repeat(64)
}
fn candidate_id() -> String {
    "b".repeat(64)
}
fn stop(id: &str) -> String {
    format!("POST /containers/{id}/stop?t=30")
}
fn start(id: &str) -> String {
    format!("POST /containers/{id}/start")
}
fn rename(id: &str, name: &str) -> String {
    format!("POST /containers/{id}/rename?name={name}")
}
fn running(mut container: Value) -> Value {
    container["State"]["Running"] = json!(true);
    container["State"]["Status"] = json!("running");
    container["State"]["Pid"] = json!(std::process::id());
    container["State"]["StartedAt"] = json!("started again");
    container
}
fn stopped(mut container: Value) -> Value {
    container["State"]["Running"] = json!(false);
    container["State"]["Status"] = json!("exited");
    container["State"]["Pid"] = json!(0);
    container
}
fn named(mut container: Value, name: &str) -> Value {
    container["Name"] = json!(format!("/{name}"));
    container
}
fn candidate(f: &Fixture) -> Value {
    let value = f.service.engine.container(&candidate_id()).unwrap();
    f.port.clear();
    value
}
fn observe(f: &Fixture, id: &str, value: Value) {
    f.port.set(format!("/containers/{id}/json"), value);
}
fn journal(f: &Fixture, markers: &[&str]) {
    for marker in markers {
        f.operation.attempt(marker).unwrap();
    }
}
fn rehearsal_refused() -> DeploymentError {
    DeploymentError::snapshot(
        "DEPLOYMENT_RESTORE_REHEARSAL_REFUSED",
        std::io::Error::other("controlled rehearsal refusal").into(),
    )
}
/// The failure of an apply that journaled its own stop.
fn restore(f: &Fixture, failure: DeploymentError) -> DeploymentError {
    let pins = f.service.pins(&f.operation).unwrap();
    let result = f
        .service
        .restoring_source(&f.operation, &pins, false, Err::<(), _>(failure));
    pins.close().unwrap();
    result.unwrap_err()
}
fn status(f: &Fixture) -> DeploymentStatus {
    f.service.status(&f.operation.plan.operation).unwrap()
}
fn restore_code(error: &DeploymentError) -> Option<&'static str> {
    error
        .source_restore()
        .and_then(SourceRestore::cause)
        .map(DeploymentError::code)
}

fn started_compatible_trial(f: &Fixture) -> Value {
    let (source, new) = (source_id(), candidate_id());
    let trial = running(named(candidate(f), "fixture"));
    let before = temporary_name(&f.operation, "before-front");
    observe(f, &source, named(f.source.clone(), &before));
    observe(f, &new, trial.clone());
    f.operation.record_boot_rehearsal().unwrap();
    f.operation
        .record("compatible-trial", &f.operation.compatible_trial_receipt())
        .unwrap();
    f.operation
        .record("bounded-cutover", &json!({"version":1}))
        .unwrap();
    f.operation
        .record("snapshot", &json!({"sha256":"c".repeat(64)}))
        .unwrap();
    for (attempt, acknowledged, id) in [
        ("stop-attempt", "stop-acknowledged", &source),
        ("old-rename-attempt", "old-renamed", &source),
        ("new-rename-attempt", "new-renamed", &new),
        ("start-attempt", "started", &new),
    ] {
        f.operation.attempt(attempt).unwrap();
        f.operation.record(acknowledged, &json!({"id":id})).unwrap();
    }
    trial
}
fn short_stop(id: &str) -> String {
    format!("POST /containers/{id}/stop?t=1")
}
fn disable_restart(id: &str) -> String {
    format!("POST /containers/{id}/update")
}
fn prepare_without_restart(f: &Fixture) {
    let mut selected = image('f');
    selected["Config"]["Labels"]["org.reverie.website.compatible-rollback"] =
        json!(format!("v1:{}", image('e')["Id"].as_str().unwrap()));
    let image_id = selected["Id"].as_str().unwrap();
    f.port.set(format!("/images/{image_id}/json"), selected);
    let body = f
        .service
        .compatible_trial_body(&f.operation)
        .unwrap()
        .unwrap();
    assert_eq!(
        body["HostConfig"]["RestartPolicy"],
        Operation::restart_disabled()
    );
    assert_eq!(
        f.operation.plan.body["HostConfig"]["RestartPolicy"]["Name"],
        "unless-stopped"
    );
}

#[test]
fn a_trial_created_without_restart_recovers_from_an_already_exited_candidate() {
    namespace(
        "a_trial_created_without_restart_recovers_from_an_already_exited_candidate",
        || {
            let f = Fixture::unless_stopped();
            let (source, new) = (source_id(), candidate_id());
            prepare_without_restart(&f);
            let mut exited = stopped(started_compatible_trial(&f));
            exited["HostConfig"]["RestartPolicy"] = Operation::restart_disabled();
            observe(&f, &new, exited.clone());
            let stop = short_stop(&new);
            f.port.statuses(&stop, vec![(304, Value::Null)]);
            let failed = temporary_name(&f.operation, "failed-front");
            f.port
                .effect(rename(&new, &failed), vec![(&new, named(exited, &failed))]);
            f.port.effect(
                rename(&source, "fixture"),
                vec![(&source, f.source.clone())],
            );
            f.port
                .effect(start(&source), vec![(&source, running(f.source.clone()))]);
            f.ready_source();
            let error = restore(&f, DeploymentError::new("DEPLOYMENT_WEBSITE_EXITED"));
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::Restored)
            ));
            assert_eq!(
                f.port.posts(),
                vec![
                    stop,
                    rename(&new, &failed),
                    rename(&source, "fixture"),
                    start(&source)
                ]
            );
            f.close_adoption();
        },
    );
}

#[test]
fn a_ready_trial_reinstates_the_original_restart_policy_once() {
    namespace(
        "a_ready_trial_reinstates_the_original_restart_policy_once",
        || {
            let f = Fixture::unless_stopped();
            let new = candidate_id();
            prepare_without_restart(&f);
            let desired = started_compatible_trial(&f);
            let mut trial = desired.clone();
            trial["HostConfig"]["RestartPolicy"] = Operation::restart_disabled();
            observe(&f, &new, trial.clone());
            let request = disable_restart(&new);
            f.port
                .effect(request.clone(), vec![(&new, desired.clone())]);
            let pins = f.service.pins(&f.operation).unwrap();
            f.service
                .promote_ready_trial_restart(&f.operation, &new, &pins, &trial)
                .unwrap();
            pins.close().unwrap();
            assert!(f.operation.trial_restart_promoted(&new).unwrap());
            assert!(!f.operation.exists("ready"));
            f.operation
                .candidate_matches(&desired, &f.service.engine)
                .unwrap();
            assert_eq!(f.port.posts(), vec![request]);
            f.close();
        },
    );
}

#[test]
fn a_completed_stopped_promotion_refusal_allows_bounded_recovery() {
    namespace(
        "a_completed_stopped_promotion_refusal_allows_bounded_recovery",
        || {
            let f = Fixture::unless_stopped();
            let (source, candidate) = (source_id(), candidate_id());
            prepare_without_restart(&f);
            let mut trial = started_compatible_trial(&f);
            trial["HostConfig"]["RestartPolicy"] = Operation::restart_disabled();
            observe(&f, &candidate, trial.clone());
            let exited = stopped(trial.clone());
            let update = disable_restart(&candidate);
            f.port
                .effect(update.clone(), vec![(&candidate, exited.clone())]);
            f.port.statuses(&update, vec![(500, json!({
                "message":format!("Cannot update container {candidate}: cannot update a stopped container")
            }))]);
            let pins = f.service.pins(&f.operation).unwrap();
            let failed_promotion = f
                .service
                .promote_ready_trial_restart(&f.operation, &candidate, &pins, &trial)
                .unwrap_err();
            pins.close().unwrap();
            assert_eq!(failed_promotion.code(), "DEPLOYMENT_WEBSITE_EXITED");
            assert!(f.operation.require_settled_forward().is_ok());
            assert!(!f.operation.exists("ready"));
            let stop = short_stop(&candidate);
            f.port.statuses(&stop, vec![(304, Value::Null)]);
            let failed = temporary_name(&f.operation, "failed-front");
            f.port.effect(
                rename(&candidate, &failed),
                vec![(&candidate, named(exited, &failed))],
            );
            f.port.effect(
                rename(&source, "fixture"),
                vec![(&source, f.source.clone())],
            );
            f.port
                .effect(start(&source), vec![(&source, running(f.source.clone()))]);
            f.ready_source();
            let error = restore(&f, failed_promotion);
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::Restored)
            ));
            assert_eq!(
                f.port.posts(),
                vec![
                    update,
                    stop,
                    rename(&candidate, &failed),
                    rename(&source, "fixture"),
                    start(&source)
                ]
            );
            f.close_adoption();
        },
    );
}

#[test]
fn a_confirmed_promotion_is_settled_even_if_the_candidate_exits_before_readback() {
    namespace(
        "a_confirmed_promotion_is_settled_even_if_the_candidate_exits_before_readback",
        || {
            let f = Fixture::unless_stopped();
            let new = candidate_id();
            prepare_without_restart(&f);
            let desired = started_compatible_trial(&f);
            let mut trial = desired.clone();
            trial["HostConfig"]["RestartPolicy"] = Operation::restart_disabled();
            observe(&f, &new, trial.clone());
            f.port
                .effect(disable_restart(&new), vec![(&new, stopped(desired))]);
            let pins = f.service.pins(&f.operation).unwrap();
            let failure = f
                .service
                .promote_ready_trial_restart(&f.operation, &new, &pins, &trial)
                .unwrap_err();
            pins.close().unwrap();
            assert_eq!(failure.code(), "DEPLOYMENT_READY_CANDIDATE_EPOCH_CHANGED");
            assert!(f.operation.trial_restart_promoted(&new).unwrap());
            assert!(f.operation.require_settled_forward().is_ok());
            assert!(!f.operation.exists("ready"));
            f.close();
        },
    );
}

#[test]
fn a_trial_cannot_start_through_the_combined_no_backup_apply() {
    namespace(
        "a_trial_cannot_start_through_the_combined_no_backup_apply",
        || {
            let f = Fixture::unless_stopped();
            prepare_without_restart(&f);
            let refused = f
                .service
                .apply_without_backup_before(
                    &f.operation.plan.operation,
                    Instant::now() + Duration::from_secs(10),
                )
                .err()
                .unwrap();
            assert_eq!(refused.code(), "DEPLOYMENT_BOUNDED_TRIAL_REQUIRED");
            assert!(f.port.posts().is_empty());
            f.close();
        },
    );
}

#[test]
fn an_exited_compatible_trial_is_fenced_before_accepting_the_already_stopped_reply() {
    namespace(
        "an_exited_compatible_trial_is_fenced_before_accepting_the_already_stopped_reply",
        || {
            let f = Fixture::unless_stopped();
            let (source, new) = (source_id(), candidate_id());
            let mut exited = stopped(started_compatible_trial(&f));
            observe(&f, &new, exited.clone());
            exited["HostConfig"]["RestartPolicy"] = json!({"Name":"no","MaximumRetryCount":0});
            let update = disable_restart(&new);
            f.port.effect(update.clone(), vec![(&new, exited.clone())]);
            let stop = short_stop(&new);
            f.port.statuses(&stop, vec![(304, Value::Null)]);
            let failed = temporary_name(&f.operation, "failed-front");
            f.port
                .effect(rename(&new, &failed), vec![(&new, named(exited, &failed))]);
            f.port.effect(
                rename(&source, "fixture"),
                vec![(&source, f.source.clone())],
            );
            f.port
                .effect(start(&source), vec![(&source, running(f.source.clone()))]);
            f.ready_source();
            let error = restore(&f, DeploymentError::new("DEPLOYMENT_WEBSITE_EXITED"));
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::Restored)
            ));
            assert!(f.operation.trial_restart_disabled(&new).unwrap());
            assert_eq!(
                f.port.posts(),
                vec![
                    update,
                    stop,
                    rename(&new, &failed),
                    rename(&source, "fixture"),
                    start(&source)
                ]
            );
            f.close_adoption();
        },
    );
}

#[test]
fn an_unacknowledged_compatible_restart_fence_prevents_fresh_rollback_effects() {
    namespace(
        "an_unacknowledged_compatible_restart_fence_prevents_fresh_rollback_effects",
        || {
            let f = Fixture::unless_stopped();
            started_compatible_trial(&f);
            let request = disable_restart(&candidate_id());
            f.port.lose(&request);
            let error = restore(&f, DeploymentError::new("DEPLOYMENT_WEBSITE_EXITED"));
            assert_eq!(
                restore_code(&error),
                Some("DEPLOYMENT_FORWARD_EFFECT_UNSETTLED")
            );
            assert_eq!(status(&f).stage, "FORWARD_EFFECT_UNSETTLED");
            let refused = f
                .service
                .rollback(&f.operation.plan.operation)
                .err()
                .unwrap();
            assert_eq!(refused.code(), "DEPLOYMENT_FORWARD_EFFECT_UNSETTLED");
            assert_eq!(f.port.posts(), vec![request]);
            f.close();
        },
    );
}

#[test]
fn a_confirmed_compatible_start_can_stop_once_and_restore_the_original() {
    namespace(
        "a_confirmed_compatible_start_can_stop_once_and_restore_the_original",
        || {
            let f = Fixture::new();
            let (source, new) = (source_id(), candidate_id());
            let trial = stopped(started_compatible_trial(&f));
            let request = short_stop(&new);
            f.port.effect(request.clone(), vec![(&new, trial.clone())]);
            f.port.statuses(&request, vec![(204, Value::Null)]);
            let failed = temporary_name(&f.operation, "failed-front");
            f.port
                .effect(rename(&new, &failed), vec![(&new, named(trial, &failed))]);
            f.port.effect(
                rename(&source, "fixture"),
                vec![(&source, f.source.clone())],
            );
            f.port
                .effect(start(&source), vec![(&source, running(f.source.clone()))]);
            f.ready_source();
            let failure = DeploymentError::new("DEPLOYMENT_WEBSITE_EXITED");
            let error = restore(&f, failure);
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::Restored)
            ));
            assert_eq!(
                f.port.posts(),
                vec![
                    request,
                    rename(&new, &failed),
                    rename(&source, "fixture"),
                    start(&source)
                ]
            );
            assert_eq!(status(&f).stage, "RESTORED");
            f.close_adoption();
        },
    );
}

#[test]
fn an_unacknowledged_compatible_stop_prevents_fresh_rollback_effects() {
    namespace(
        "an_unacknowledged_compatible_stop_prevents_fresh_rollback_effects",
        || {
            let f = Fixture::new();
            started_compatible_trial(&f);
            let request = short_stop(&candidate_id());
            f.port.lose(&request);
            let error = restore(&f, DeploymentError::new("DEPLOYMENT_WEBSITE_EXITED"));
            assert_eq!(
                restore_code(&error),
                Some("DEPLOYMENT_FORWARD_EFFECT_UNSETTLED")
            );
            assert_eq!(status(&f).stage, "FORWARD_EFFECT_UNSETTLED");
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::NotAttempted(_))
            ));
            let refused = f
                .service
                .rollback(&f.operation.plan.operation)
                .err()
                .unwrap();
            assert_eq!(refused.code(), "DEPLOYMENT_FORWARD_EFFECT_UNSETTLED");
            assert_eq!(f.port.posts(), vec![request]);
            f.close();
        },
    );
}

#[test]
fn a_new_candidate_epoch_after_the_compatible_stop_refuses_source_start() {
    namespace(
        "a_new_candidate_epoch_after_the_compatible_stop_refuses_source_start",
        || {
            let f = Fixture::new();
            let trial = stopped(started_compatible_trial(&f));
            let new = candidate_id();
            let receipt = json!({"id":new,"startedAt":trial["State"]["StartedAt"]});
            for phase in ["compatible-trial-stop-attempt", "compatible-trial-stopped"] {
                f.operation.record(phase, &receipt).unwrap();
            }
            let mut changed = trial;
            changed["State"]["StartedAt"] = json!("different epoch");
            observe(&f, &new, changed);
            let error = f
                .service
                .rollback(&f.operation.plan.operation)
                .err()
                .unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_CANDIDATE_STOP_UNCONFIRMED");
            assert!(f.port.posts().is_empty());
            f.close();
        },
    );
}

#[test]
fn a_refused_rehearsal_after_the_stop_starts_the_original_console_again() {
    namespace(
        "a_refused_rehearsal_after_the_stop_starts_the_original_console_again",
        || {
            let f = Fixture::new();
            let source = source_id();
            journal(&f, &["stop-attempt"]);
            f.port.effect(
                start(&source),
                vec![(source.as_str(), running(f.source.clone()))],
            );
            f.ready_source();
            let error = restore(&f, rehearsal_refused());
            assert_eq!(error.code(), "DEPLOYMENT_RESTORE_REHEARSAL_REFUSED");
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::Restored)
            ));
            assert_eq!(f.port.posts(), vec![start(&source)]);
            let status = status(&f);
            assert_eq!(status.stage, "RESTORED");
            let decision = status.automatic_restore.unwrap();
            assert_eq!(decision["decision"], "ADMITTED");
            assert_eq!(decision["outcome"], "RESTORED");
            assert_eq!(
                decision["cause"]["error"]["code"],
                "DEPLOYMENT_RESTORE_REHEARSAL_REFUSED"
            );
            assert_eq!(
                decision["cause"]["error"]["snapshot"]["code"],
                "SNAPSHOT_IO"
            );
            f.close_adoption();
        },
    );
}

#[test]
fn a_failure_between_the_two_renames_returns_the_name_and_starts_the_original() {
    namespace(
        "a_failure_between_the_two_renames_returns_the_name_and_starts_the_original",
        || {
            let f = Fixture::new();
            let source = source_id();
            let before = temporary_name(&f.operation, "before-front");
            observe(&f, &source, named(f.source.clone(), &before));
            journal(
                &f,
                &[
                    "stop-attempt",
                    "old-rename-attempt",
                    "old-renamed",
                    "new-rename-attempt",
                ],
            );
            f.port.effect(
                rename(&source, "fixture"),
                vec![(source.as_str(), f.source.clone())],
            );
            f.port.effect(
                start(&source),
                vec![(source.as_str(), running(f.source.clone()))],
            );
            f.ready_source();
            let error = restore(&f, DeploymentError::new("DEPLOYMENT_ENGINE_REFUSED"));
            assert_eq!(error.code(), "DEPLOYMENT_ENGINE_REFUSED");
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::Restored)
            ));
            assert_eq!(
                f.port.posts(),
                vec![rename(&source, "fixture"), start(&source)]
            );
            assert_eq!(status(&f).stage, "RESTORED");
            f.close_adoption();
        },
    );
}

#[test]
fn a_refused_candidate_start_swaps_the_names_back_and_starts_the_original() {
    namespace(
        "a_refused_candidate_start_swaps_the_names_back_and_starts_the_original",
        || {
            let f = Fixture::new();
            let (source, new) = (source_id(), candidate_id());
            let created = candidate(&f);
            let before = temporary_name(&f.operation, "before-front");
            let failed = temporary_name(&f.operation, "failed-front");
            observe(&f, &source, named(f.source.clone(), &before));
            observe(&f, &new, named(created.clone(), "fixture"));
            journal(
                &f,
                &[
                    "stop-attempt",
                    "old-rename-attempt",
                    "old-renamed",
                    "new-rename-attempt",
                    "new-renamed",
                    "start-attempt",
                ],
            );
            f.port.effect(
                rename(&new, &failed),
                vec![(new.as_str(), named(created, &failed))],
            );
            f.port.effect(
                rename(&source, "fixture"),
                vec![(source.as_str(), f.source.clone())],
            );
            f.port.effect(
                start(&source),
                vec![(source.as_str(), running(f.source.clone()))],
            );
            f.ready_source();
            let error = restore(&f, DeploymentError::new("DEPLOYMENT_ENGINE_REFUSED"));
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::Restored)
            ));
            assert_eq!(
                f.port.posts(),
                vec![
                    rename(&new, &failed),
                    rename(&source, "fixture"),
                    start(&source)
                ]
            );
            assert_eq!(status(&f).stage, "RESTORED");
            f.close_adoption();
        },
    );
}

#[test]
fn a_candidate_that_has_run_is_never_replaced_automatically() {
    namespace(
        "a_candidate_that_has_run_is_never_replaced_automatically",
        || {
            let f = Fixture::new();
            let new = candidate_id();
            let mut exited = named(candidate(&f), "fixture");
            exited["State"]["Status"] = json!("exited");
            observe(&f, &new, exited);
            journal(
                &f,
                &[
                    "stop-attempt",
                    "old-rename-attempt",
                    "new-rename-attempt",
                    "start-attempt",
                ],
            );
            let error = restore(&f, DeploymentError::new("DEPLOYMENT_WEBSITE_EXITED"));
            assert_eq!(error.code(), "DEPLOYMENT_WEBSITE_EXITED");
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::NotAttempted(_))
            ));
            assert_eq!(restore_code(&error), Some(CANDIDATE_STARTED));
            assert!(f.port.posts().is_empty());
            assert!(!f.operation.exists("rollback-attempt"));
            let status = status(&f);
            assert_eq!(status.stage, "START_UNCONFIRMED");
            let decision = status.automatic_restore.unwrap();
            assert_eq!(decision["decision"], "REFUSED");
            assert_eq!(decision["outcome"], "NOT_ATTEMPTED");
            assert_eq!(decision["refusal"]["error"]["code"], CANDIDATE_STARTED);
            f.close();
        },
    );
}

#[test]
fn a_lost_engine_response_issues_no_further_request() {
    namespace("a_lost_engine_response_issues_no_further_request", || {
        let f = Fixture::new();
        journal(&f, &["stop-attempt"]);
        let lost = DeploymentError::new("DEPLOYMENT_SOURCE_STATE_CHANGED")
            .with_finalizer(DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"));
        for failure in [
            DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"),
            lost,
        ] {
            let error = restore(&f, failure);
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::NotAttempted(_))
            ));
            assert_eq!(restore_code(&error), Some(OUTCOME_UNKNOWN));
        }
        assert!(f.port.calls().is_empty());
        assert!(!f.operation.exists("rollback-attempt"));
        assert_eq!(status(&f).stage, "STOP_UNCONFIRMED");
        f.close();
    });
}

#[test]
fn a_changed_bind_refuses_before_the_one_rollback_attempt_is_used() {
    namespace(
        "a_changed_bind_refuses_before_the_one_rollback_attempt_is_used",
        || {
            use std::os::unix::fs::PermissionsExt;
            let f = Fixture::new();
            journal(&f, &["stop-attempt"]);
            let pins = f.service.pins(&f.operation).unwrap();
            let path = Path::new("/tmp/deployment/data");
            let original = std::fs::metadata(path).unwrap().permissions();
            std::fs::set_permissions(
                path,
                std::fs::Permissions::from_mode(original.mode() ^ 0o010),
            )
            .unwrap();
            let result = f.service.restoring_source(
                &f.operation,
                &pins,
                false,
                Err::<(), _>(rehearsal_refused()),
            );
            std::fs::set_permissions(path, original).unwrap();
            pins.close().unwrap();
            let error = result.unwrap_err();
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::NotAttempted(_))
            ));
            assert_eq!(restore_code(&error), Some("DEPLOYMENT_BIND_CHANGED"));
            assert!(f.port.posts().is_empty());
            assert!(!f.operation.exists("rollback-attempt"));
            assert_eq!(
                status(&f).automatic_restore.unwrap()["outcome"],
                "NOT_ATTEMPTED"
            );
            f.close();
        },
    );
}

#[test]
fn an_unproven_restore_is_closed_later_by_observation_without_any_effect() {
    namespace(
        "an_unproven_restore_is_closed_later_by_observation_without_any_effect",
        || {
            let f = Fixture::new();
            let source = source_id();
            let operation = f.operation.plan.operation.clone();
            journal(&f, &["stop-attempt"]);
            // The controlled Engine refuses the start of the original console.
            let error = restore(&f, rehearsal_refused());
            assert_eq!(error.code(), "DEPLOYMENT_RESTORE_REHEARSAL_REFUSED");
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::Unproven(_))
            ));
            assert_eq!(restore_code(&error), Some("DEPLOYMENT_ENGINE_REFUSED"));
            assert_eq!(f.port.posts(), vec![start(&source)]);
            let unproven = status(&f);
            assert_eq!(unproven.stage, "ROLLBACK_UNCONFIRMED");
            assert_eq!(unproven.automatic_restore.unwrap()["outcome"], "UNPROVEN");
            f.port.clear();
            // Still stopped: the used attempt is not repeated.
            assert_eq!(
                f.service.rollback(&operation).err().unwrap().code(),
                "DEPLOYMENT_ROLLBACK_ALREADY_ATTEMPTED"
            );
            assert!(!f.operation.exists("restored"));
            // Once the original console is observed running and ready, the
            // same command records that and issues nothing.
            observe(&f, &source, running(f.source.clone()));
            f.ready_source();
            assert_eq!(f.service.rollback(&operation).unwrap().stage, "RESTORED");
            assert!(f.port.posts().is_empty());
            assert_eq!(status(&f).automatic_restore.unwrap()["outcome"], "RESTORED");
            assert_eq!(
                f.service.rollback(&operation).err().unwrap().code(),
                "DEPLOYMENT_ROLLBACK_ALREADY_ATTEMPTED"
            );
            f.close_adoption();
        },
    );
}

#[test]
fn only_the_call_that_journaled_the_stop_restores_and_success_is_untouched() {
    namespace(
        "only_the_call_that_journaled_the_stop_restores_and_success_is_untouched",
        || {
            let f = Fixture::new();
            journal(&f, &["stop-attempt"]);
            let pins = f.service.pins(&f.operation).unwrap();
            let earlier = f
                .service
                .restoring_source(&f.operation, &pins, true, Err::<(), _>(rehearsal_refused()))
                .unwrap_err();
            assert!(earlier.source_restore().is_none());
            assert_eq!(
                f.service
                    .restoring_source(&f.operation, &pins, false, Ok(7))
                    .unwrap(),
                7
            );
            pins.close().unwrap();
            assert!(f.port.calls().is_empty());
            assert!(!f.operation.exists("automatic-restore"));
            assert!(status(&f).automatic_restore.is_none());
            f.close();
        },
    );
}

#[test]
fn a_failure_before_the_stop_restores_nothing() {
    namespace("a_failure_before_the_stop_restores_nothing", || {
        let f = Fixture::new();
        let error = restore(&f, DeploymentError::new("DEPLOYMENT_CANDIDATE_CHANGED"));
        assert!(error.source_restore().is_none());
        assert!(f.port.calls().is_empty());
        assert!(!f.operation.exists("automatic-restore"));
        f.close();
    });
}

#[test]
fn apply_restarts_the_office_when_the_first_rename_is_refused_after_the_stop() {
    namespace(
        "apply_restarts_the_office_when_the_first_rename_is_refused_after_the_stop",
        || {
            let f = Fixture::live_accounts();
            let source = source_id();
            let before = temporary_name(&f.operation, "before-front");
            f.port.effect(
                stop(&source),
                vec![(source.as_str(), stopped(f.source.clone()))],
            );
            f.port.effect(
                start(&source),
                vec![(source.as_str(), running(f.source.clone()))],
            );
            f.ready_source();
            let error = f
                .service
                .apply_live_without_backup(&f.operation.plan.operation)
                .err()
                .unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_ENGINE_REFUSED");
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::Restored)
            ));
            assert_eq!(
                f.port.posts(),
                vec![stop(&source), rename(&source, &before), start(&source)]
            );
            assert_eq!(status(&f).stage, "RESTORED");
            f.close_adoption();
        },
    );
}

#[test]
fn apply_returns_to_the_original_office_when_the_new_console_cannot_start() {
    namespace(
        "apply_returns_to_the_original_office_when_the_new_console_cannot_start",
        || {
            let f = Fixture::live_accounts();
            let (source, new) = (source_id(), candidate_id());
            let created = candidate(&f);
            let before = temporary_name(&f.operation, "before-front");
            let failed = temporary_name(&f.operation, "failed-front");
            let down = stopped(f.source.clone());
            f.port
                .effect(stop(&source), vec![(source.as_str(), down.clone())]);
            f.port.effect(
                rename(&source, &before),
                vec![(source.as_str(), named(down.clone(), &before))],
            );
            f.port.effect(
                rename(&new, "fixture"),
                vec![(new.as_str(), named(created.clone(), "fixture"))],
            );
            f.port.effect(
                rename(&new, &failed),
                vec![(new.as_str(), named(created, &failed))],
            );
            f.port
                .effect(rename(&source, "fixture"), vec![(source.as_str(), down)]);
            f.port.effect(
                start(&source),
                vec![(source.as_str(), running(f.source.clone()))],
            );
            f.ready_source();
            let error = f
                .service
                .apply_live_without_backup(&f.operation.plan.operation)
                .err()
                .unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_ENGINE_REFUSED");
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::Restored)
            ));
            assert_eq!(
                f.port.posts(),
                vec![
                    stop(&source),
                    rename(&source, &before),
                    rename(&new, "fixture"),
                    start(&new),
                    rename(&new, &failed),
                    rename(&source, "fixture"),
                    start(&source),
                ]
            );
            assert!(!f.operation.exists("started"));
            assert_eq!(status(&f).stage, "RESTORED");
            f.close_adoption();
        },
    );
}

#[test]
fn apply_leaves_a_new_console_that_ran_and_exited_for_the_owner() {
    namespace(
        "apply_leaves_a_new_console_that_ran_and_exited_for_the_owner",
        || {
            let f = Fixture::live_accounts();
            let (source, new) = (source_id(), candidate_id());
            let created = named(candidate(&f), "fixture");
            let before = temporary_name(&f.operation, "before-front");
            let down = stopped(f.source.clone());
            let mut exited = created.clone();
            exited["State"]["Status"] = json!("exited");
            f.port
                .effect(stop(&source), vec![(source.as_str(), down.clone())]);
            f.port.effect(
                rename(&source, &before),
                vec![(source.as_str(), named(down, &before))],
            );
            f.port
                .effect(rename(&new, "fixture"), vec![(new.as_str(), created)]);
            f.port.effect(start(&new), vec![(new.as_str(), exited)]);
            let error = f
                .service
                .apply_live_without_backup(&f.operation.plan.operation)
                .err()
                .unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_WEBSITE_EXITED");
            assert_eq!(restore_code(&error), Some(CANDIDATE_STARTED));
            assert_eq!(
                f.port.posts(),
                vec![
                    stop(&source),
                    rename(&source, &before),
                    rename(&new, "fixture"),
                    start(&new),
                ]
            );
            assert!(!f.operation.exists("rollback-attempt"));
            assert_eq!(status(&f).stage, "START_UNCONFIRMED");
            f.close();
        },
    );
}

fn model_container(labelled: bool, running: bool) -> Value {
    let labels = if labelled {
        json!({"org.reverie.purpose":"office-model-v1","reverie.office.model.office":"fixture"})
    } else {
        json!({"org.reverie.purpose":"something-else"})
    };
    json!({"Id":"9".repeat(64),"Name":"/fixture-model","Config":{"Labels":labels},
        "State":{"Running":running,"Pid":if running { 7 } else { 0 }}})
}
fn model_container_outcome(f: &Fixture) -> Value {
    let record: Value = serde_json::from_slice(
        &std::fs::read(f.operation.directory.join("model-container-stop.json")).unwrap(),
    )
    .unwrap();
    record["data"].clone()
}
/// Restores the original office that requests its GPU itself, as after a refused rehearsal.
fn restore_gpu_office(f: &Fixture) {
    let source = source_id();
    journal(f, &["stop-attempt"]);
    f.port.effect(
        start(&source),
        vec![(source.as_str(), running(f.source.clone()))],
    );
    f.ready_source();
    let error = restore(f, rehearsal_refused());
    assert!(matches!(
        error.source_restore(),
        Some(SourceRestore::Restored)
    ));
}

#[test]
fn restoring_an_office_with_its_own_gpu_stops_the_newer_model_container_first() {
    namespace(
        "restoring_an_office_with_its_own_gpu_stops_the_newer_model_container_first",
        || {
            let f = Fixture::gpu_office();
            assert!(f.operation.plan.body["HostConfig"]["DeviceRequests"].is_null());
            assert!(
                f.operation
                    .plan
                    .preview
                    .model_container
                    .as_ref()
                    .unwrap()
                    .moved_from_office
            );
            let model = "9".repeat(64);
            f.port.set(
                "/containers/fixture-model/json".into(),
                model_container(true, true),
            );
            f.port.effect(
                stop(&model),
                vec![(model.as_str(), model_container(true, false))],
            );
            restore_gpu_office(&f);
            // Stopped, never removed, before the original office starts with the GPU again.
            assert_eq!(f.port.posts(), vec![stop(&model), start(&source_id())]);
            assert_eq!(model_container_outcome(&f)["outcome"], "STOPPED");
            assert_eq!(status(&f).stage, "RESTORED");
            f.close_adoption();
        },
    );
}

/// One restore beside a model container in the given state; only the original office starts.
fn restore_beside(fact: Option<Value>, outcome: &str) {
    let f = Fixture::gpu_office();
    match fact {
        Some(Value::Null) => {}
        Some(container) => f
            .port
            .set("/containers/fixture-model/json".into(), container),
        None => f.port.absent("fixture-model"),
    }
    restore_gpu_office(&f);
    assert_eq!(f.port.posts(), vec![start(&source_id())], "{outcome}");
    assert_eq!(model_container_outcome(&f)["outcome"], outcome);
    f.close_adoption();
}

#[test]
fn restoring_never_touches_a_container_the_office_did_not_make() {
    namespace(
        "restoring_never_touches_a_container_the_office_did_not_make",
        || {
            restore_beside(
                Some(model_container(false, true)),
                "NOT_THE_OFFICE_MODEL_CONTAINER",
            )
        },
    );
}

#[test]
fn restoring_leaves_a_stopped_model_container_as_it_is() {
    namespace(
        "restoring_leaves_a_stopped_model_container_as_it_is",
        || {
            restore_beside(Some(model_container(true, false)), "NOT_RUNNING");
        },
    );
}

#[test]
fn restoring_goes_on_without_a_model_container() {
    namespace("restoring_goes_on_without_a_model_container", || {
        restore_beside(None, "ABSENT");
    });
}

#[test]
fn an_engine_that_does_not_answer_for_the_model_container_does_not_keep_the_office_down() {
    namespace(
        "an_engine_that_does_not_answer_for_the_model_container_does_not_keep_the_office_down",
        || restore_beside(Some(Value::Null), "UNKNOWN"),
    );
}

#[test]
fn restoring_an_office_that_never_had_its_gpu_moved_asks_nothing_of_a_model_container() {
    namespace(
        "restoring_an_office_that_never_had_its_gpu_moved_asks_nothing_of_a_model_container",
        || {
            let f = Fixture::new();
            assert!(f.operation.plan.preview.model_container.is_none());
            restore_gpu_office(&f);
            assert!(
                f.port
                    .calls()
                    .iter()
                    .all(|call| !call.contains("fixture-model"))
            );
            assert!(
                !f.operation
                    .directory
                    .join("model-container-stop.json")
                    .exists()
            );
            f.close_adoption();
        },
    );
}

#[test]
fn a_model_container_stop_that_cannot_be_journaled_still_starts_the_original_office() {
    namespace(
        "a_model_container_stop_that_cannot_be_journaled_still_starts_the_original_office",
        || {
            let f = Fixture::gpu_office();
            f.port.absent("fixture-model");
            // The record cannot be written (as on a full disk): something already holds its name.
            std::fs::create_dir(f.operation.directory.join("model-container-stop.json")).unwrap();
            restore_gpu_office(&f);
            assert_eq!(f.port.posts(), vec![start(&source_id())]);
            assert_eq!(status(&f).stage, "RESTORED");
            std::fs::remove_dir(f.operation.directory.join("model-container-stop.json")).unwrap();
            f.close_adoption();
        },
    );
}

/// The ID of the default bridge Docker created again when it restarted.
fn bridge() -> String {
    "3".repeat(64)
}
/// The failure of an apply whose Engine restarted after the stop, with the
/// bind pins it held from before the stop.
fn restore_across_restart(f: &Fixture, failure: DeploymentError) -> DeploymentError {
    let pins = f.service.pins(&f.operation).unwrap();
    f.port.restart_engine(&bridge());
    let result = f
        .service
        .restoring_source(&f.operation, &pins, false, Err::<(), _>(failure));
    pins.close().unwrap();
    result.unwrap_err()
}
fn assert_restarted_and_restored(f: &Fixture, error: &DeploymentError, cause: &str) {
    assert_eq!(error.code(), "DEPLOYMENT_ENGINE_RESTARTED");
    assert_eq!(error.finalization_code(), Some(cause));
    assert!(matches!(
        error.source_restore(),
        Some(SourceRestore::Restored)
    ));
    let status = status(f);
    assert_eq!(status.stage, "RESTORED");
    let decision = status.automatic_restore.unwrap();
    assert_eq!(decision["decision"], "ADMITTED");
    assert_eq!(decision["outcome"], "RESTORED");
    assert_eq!(
        decision["cause"]["error"]["code"],
        "DEPLOYMENT_ENGINE_RESTARTED"
    );
    assert_eq!(decision["cause"]["error"]["finalization"][0]["code"], cause);
}

#[test]
fn an_engine_restart_in_the_stop_window_starts_the_original_office_again() {
    namespace(
        "an_engine_restart_in_the_stop_window_starts_the_original_office_again",
        || {
            let f = Fixture::engine_bind();
            let source = source_id();
            journal(&f, &["stop-attempt"]);
            f.port.effect(
                start(&source),
                vec![(source.as_str(), running(f.source.clone()))],
            );
            f.ready_source();
            // As in the field: the frozen bridge is gone when the source is checked again.
            let error =
                restore_across_restart(&f, DeploymentError::new("DEPLOYMENT_ENGINE_REFUSED"));
            assert_restarted_and_restored(&f, &error, "DEPLOYMENT_ENGINE_REFUSED");
            let detail = error.detail().unwrap();
            assert_eq!(detail["engineSocketReplaced"], true);
            assert_eq!(detail["defaultBridgeRecreated"], true);
            assert_eq!(f.port.posts(), vec![start(&source)]);
            f.close_adoption();
        },
    );
}

#[test]
fn a_stop_response_lost_to_the_restart_does_not_hold_the_restore_back() {
    namespace(
        "a_stop_response_lost_to_the_restart_does_not_hold_the_restore_back",
        || {
            let f = Fixture::engine_bind();
            let source = source_id();
            journal(&f, &["stop-attempt"]);
            // The stop went to the daemon that then exited; its socket file is replaced.
            let lost = lost_stop(&f);
            f.port.effect(
                start(&source),
                vec![(source.as_str(), running(f.source.clone()))],
            );
            f.ready_source();
            let error = restore_across_restart(&f, lost);
            assert_restarted_and_restored(&f, &error, "DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN");
            assert_eq!(f.port.posts(), vec![stop(&source), start(&source)]);
            f.close_adoption();
        },
    );
}

#[test]
fn an_engine_that_answers_again_only_after_a_while_is_waited_for() {
    namespace(
        "an_engine_that_answers_again_only_after_a_while_is_waited_for",
        || {
            let f = Fixture::new();
            let source = source_id();
            journal(&f, &["stop-attempt"]);
            f.port.statuses(
                "/version",
                vec![
                    (500, json!({"message":"starting"})),
                    (500, json!({"message":"starting"})),
                    (200, json!({"ApiVersion":"1.51"})),
                ],
            );
            f.port.effect(
                start(&source),
                vec![(source.as_str(), running(f.source.clone()))],
            );
            f.ready_source();
            let error =
                restore_across_restart(&f, DeploymentError::new("DEPLOYMENT_IO_UNAVAILABLE"));
            assert_restarted_and_restored(&f, &error, "DEPLOYMENT_IO_UNAVAILABLE");
            let detail = error.detail().unwrap();
            assert_eq!(detail["engineSocketReplaced"], false);
            assert_eq!(detail["defaultBridgeRecreated"], true);
            let waits = f
                .port
                .calls()
                .iter()
                .filter(|call| *call == "GET /version")
                .count();
            assert_eq!(waits, 3);
            f.close_adoption();
        },
    );
}

#[test]
fn apply_brings_the_office_back_when_the_engine_restarts_after_the_stop() {
    namespace(
        "apply_brings_the_office_back_when_the_engine_restarts_after_the_stop",
        || {
            let f = Fixture::live_accounts();
            let source = source_id();
            f.port.effect(
                stop(&source),
                vec![(source.as_str(), stopped(f.source.clone()))],
            );
            f.port.restart_after(stop(&source), &bridge());
            f.port.effect(
                start(&source),
                vec![(source.as_str(), running(f.source.clone()))],
            );
            f.ready_source();
            let error = f
                .service
                .apply_live_without_backup(&f.operation.plan.operation)
                .err()
                .unwrap();
            // The check right after the stop asks for the frozen bridge, which is gone.
            assert_restarted_and_restored(&f, &error, "DEPLOYMENT_ENGINE_REFUSED");
            assert_eq!(f.port.posts(), vec![stop(&source), start(&source)]);
            assert!(!f.operation.exists("old-rename-attempt"));
            f.close_adoption();
        },
    );
}

#[test]
fn an_update_never_continues_across_an_engine_restart() {
    namespace("an_update_never_continues_across_an_engine_restart", || {
        let f = Fixture::engine_bind();
        f.port.restart_engine(&bridge());
        let error = f.service.apply(&f.operation.plan.operation).err().unwrap();
        assert_eq!(error.code(), "DEPLOYMENT_BIND_CHANGED");
        assert!(error.source_restore().is_none());
        assert!(f.port.posts().is_empty());
        assert!(!f.operation.exists("stop-attempt"));
        f.close();
    });
}

/// The stop of the original office, sent and its response lost.
fn lost_stop(f: &Fixture) -> DeploymentError {
    let source = source_id();
    f.port.lose(&stop(&source));
    let lost = f.service.engine.stop(&source).unwrap_err();
    assert_eq!(lost.code(), "DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN");
    lost
}
fn assert_held_for_the_owner(f: &Fixture, error: &DeploymentError) {
    assert_eq!(error.code(), "DEPLOYMENT_ENGINE_RESTARTED");
    assert!(matches!(
        error.source_restore(),
        Some(SourceRestore::NotAttempted(_))
    ));
    assert_eq!(restore_code(error), Some(OUTCOME_UNKNOWN));
    assert!(!f.operation.exists("rollback-attempt"));
    assert_eq!(status(f).automatic_restore.unwrap()["decision"], "REFUSED");
}

#[test]
fn a_candidate_start_lost_to_a_restart_is_never_followed_by_a_restore() {
    namespace(
        "a_candidate_start_lost_to_a_restart_is_never_followed_by_a_restore",
        || {
            let f = Fixture::engine_bind();
            journal(
                &f,
                &[
                    "stop-attempt",
                    "old-rename-attempt",
                    "old-renamed",
                    "new-rename-attempt",
                    "new-renamed",
                    "start-attempt",
                ],
            );
            // A restarted daemon still shows a candidate `created` whose task it
            // killed; the candidate may have run and changed the data.
            let error = restore_across_restart(
                &f,
                DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"),
            );
            assert_held_for_the_owner(&f, &error);
            assert!(f.port.posts().is_empty());
            f.close();
        },
    );
}

#[test]
fn a_stop_queued_on_the_new_socket_holds_the_restore_back() {
    namespace(
        "a_stop_queued_on_the_new_socket_holds_the_restore_back",
        || {
            let f = Fixture::engine_bind();
            journal(&f, &["stop-attempt"]);
            let pins = f.service.pins(&f.operation).unwrap();
            f.port.restart_engine(&bridge());
            // Sent to the new socket: the new daemon may still carry it out.
            let lost = lost_stop(&f);
            let error = f
                .service
                .restoring_source(&f.operation, &pins, false, Err::<(), _>(lost))
                .unwrap_err();
            pins.close().unwrap();
            assert_held_for_the_owner(&f, &error);
            assert_eq!(f.port.posts(), vec![stop(&source_id())]);
            f.close();
        },
    );
}
