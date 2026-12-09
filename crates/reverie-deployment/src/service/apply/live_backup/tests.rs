use super::*;
use crate::{error::SourceRestore, service::rollback::network_tests::fixture::Fixture};

#[test]
fn the_office_is_stopped_only_while_little_is_left_to_read() {
    let pending = |entries, bytes| Pending { entries, bytes };
    assert!(admitted(pending(0, 0)).is_ok());
    assert!(admitted(pending(STOPPED_ENTRIES, STOPPED_BYTES)).is_ok());
    for unsettled in [
        pending(STOPPED_ENTRIES + 1, 0),
        pending(1, STOPPED_BYTES + 1),
    ] {
        let error = admitted(unsettled).unwrap_err();
        assert_eq!(error.code(), "DEPLOYMENT_LIVE_BACKUP_UNSETTLED");
        assert_eq!(error.detail().unwrap()["pendingBytes"], unsettled.bytes);
    }
}

#[test]
fn cutover_and_restore_share_one_window() {
    let start = Instant::now();
    let window = CutoverWindow::from_budget(start, NonZeroU32::new(60).unwrap());
    assert_eq!(
        window.forward_end.duration_since(start),
        Duration::from_secs(40)
    );
    assert_eq!(
        window.recovery_end.duration_since(start),
        Duration::from_secs(60)
    );
}

#[test]
fn a_bounded_delta_can_restore_the_source_during_the_reserved_window() {
    crate::test_namespace::run(
        "service::apply::live_backup::tests::a_bounded_delta_can_restore_the_source_during_the_reserved_window",
        || {
            let f = Fixture::new();
            let source_id = "a".repeat(64);
            let mut stopped = f.source.clone();
            stopped["State"]["Running"] = json!(false);
            stopped["State"]["Status"] = json!("exited");
            stopped["State"]["Pid"] = json!(0);
            f.port.set(format!("/containers/{source_id}/json"), stopped);
            let mut running = f.source.clone();
            running["State"]["Running"] = json!(true);
            running["State"]["Status"] = json!("running");
            running["State"]["Pid"] = json!(std::process::id());
            running["State"]["StartedAt"] = json!("source restored");
            let start = format!("POST /containers/{source_id}/start");
            f.port.effect(start.clone(), vec![(&source_id, running)]);
            f.ready_source();
            let pins = f.service.pins(&f.operation).unwrap();
            let now = Instant::now();
            let error = f
                .service
                .apply_bounded_live(
                    &f.operation,
                    &pins,
                    CutoverWindow {
                        forward_end: now,
                        recovery_end: now + Duration::from_secs(5),
                    },
                    |deadline| {
                        // The forward path had already confirmed its one stop before the delta expired.
                        f.operation.attempt("stop-attempt").unwrap();
                        deadline.check()
                    },
                )
                .unwrap_err();
            pins.close().unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_OPERATION_DEADLINE");
            assert!(
                matches!(error.source_restore(), Some(SourceRestore::Restored)),
                "{error:?}"
            );
            assert_eq!(f.port.posts(), [start]);
            f.close_adoption();
        },
    );
}

#[test]
fn a_timed_out_observation_after_a_confirmed_stop_allows_exactly_one_restore() {
    crate::test_namespace::run(
        "service::apply::live_backup::tests::a_timed_out_observation_after_a_confirmed_stop_allows_exactly_one_restore",
        || {
            let f = Fixture::new();
            let source = "a".repeat(64);
            let mut stopped = f.source.clone();
            stopped["State"]["Running"] = json!(false);
            stopped["State"]["Status"] = json!("exited");
            stopped["State"]["Pid"] = json!(0);
            let mut running = f.source.clone();
            running["State"]["Running"] = json!(true);
            running["State"]["Status"] = json!("running");
            running["State"]["Pid"] = json!(std::process::id());
            running["State"]["StartedAt"] = json!("source restored");
            let stop = format!("POST /containers/{source}/stop?t=30");
            let start = format!("POST /containers/{source}/start");
            f.port.effect(stop.clone(), vec![(&source, stopped)]);
            f.port.effect(start.clone(), vec![(&source, running)]);
            f.ready_source();
            let pins = f.service.pins(&f.operation).unwrap();
            let now = Instant::now();
            let error = f
                .service
                .apply_bounded_live(
                    &f.operation,
                    &pins,
                    CutoverWindow {
                        forward_end: now + Duration::from_millis(500),
                        recovery_end: now + Duration::from_secs(5),
                    },
                    |deadline| {
                        f.operation.attempt("stop-attempt")?;
                        deadline.check()?;
                        f.service.engine.stop(&source)?;
                        f.port
                            .withhold_once(&format!("GET /containers/{source}/json"));
                        f.service.source_current(&f.operation, false).map(|_| ())
                    },
                )
                .unwrap_err();
            pins.close().unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_ENGINE_OBSERVATION_UNCONFIRMED");
            assert!(
                matches!(error.source_restore(), Some(SourceRestore::Restored)),
                "{error:?}"
            );
            assert_eq!(f.port.posts(), [stop, start]);
            f.close_adoption();
        },
    );
}

#[test]
fn exhausted_cutover_budget_does_not_issue_an_engine_effect() {
    crate::test_namespace::run(
        "service::apply::live_backup::tests::exhausted_cutover_budget_does_not_issue_an_engine_effect",
        || {
            let f = Fixture::new();
            let pins = f.service.pins(&f.operation).unwrap();
            f.port.clear();
            let end = Instant::now();
            let result = f.service.apply_bounded_live(
                &f.operation,
                &pins,
                CutoverWindow {
                    forward_end: end,
                    recovery_end: end,
                },
                |deadline| {
                    f.operation.attempt("stop-attempt").unwrap();
                    deadline.check()
                },
            );
            let error = result.unwrap_err();
            pins.close().unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_OPERATION_DEADLINE");
            assert!(matches!(
                error.source_restore(),
                Some(SourceRestore::NotAttempted(_))
            ));
            assert!(f.port.calls().is_empty());
            assert!(!f.operation.exists("rollback-attempt"));
            f.close();
        },
    );
}

#[test]
fn blocked_delta_does_not_use_the_source_recovery_window() {
    crate::test_namespace::run(
        "service::apply::live_backup::tests::blocked_delta_does_not_use_the_source_recovery_window",
        || {
            let f = Fixture::new();
            let source = "a".repeat(64);
            let mut running = f.source.clone();
            running["State"]["Running"] = json!(true);
            running["State"]["Status"] = json!("running");
            running["State"]["Pid"] = json!(std::process::id());
            running["State"]["StartedAt"] = json!("original restored");
            let start = format!("POST /containers/{source}/start");
            f.port.effect(start.clone(), vec![(&source, running)]);
            f.ready_source();
            let pins = f.service.pins(&f.operation).unwrap();
            let (release, blocked) = mpsc::channel();
            let (started, entered) = mpsc::channel();
            let delta = StoppedDelta::spawn(move |end| {
                assert!(end.is_some());
                started.send(()).unwrap();
                blocked.recv().unwrap();
                Err(DeploymentError::new("TEST_LATE_RESULT"))
            })
            .unwrap();
            let now = Instant::now();
            let operation = &f.operation;
            let result = f.service.apply_bounded_live(
                operation,
                &pins,
                CutoverWindow {
                    forward_end: now + Duration::from_millis(500),
                    recovery_end: now + Duration::from_secs(5),
                },
                move |deadline| {
                    operation.attempt("stop-attempt")?;
                    delta.finish(deadline.within(STOPPED)).map(|_| ())
                },
            );
            entered.recv_timeout(Duration::from_secs(1)).unwrap();
            release.send(()).unwrap();
            let error = result.unwrap_err();
            assert_eq!(error.code(), "DEPLOYMENT_CUTOVER_DELTA_DEADLINE");
            assert!(
                matches!(error.source_restore(), Some(SourceRestore::Restored)),
                "{error:?}"
            );
            assert!(!f.operation.exists("snapshot"));
            assert_eq!(f.port.posts(), [start]);
            pins.close().unwrap();
            f.close_adoption();
        },
    );
}

#[test]
fn a_new_process_refuses_rollback_after_unacknowledged_rename_or_start() {
    crate::test_namespace::run(
        "service::apply::live_backup::tests::a_new_process_refuses_rollback_after_unacknowledged_rename_or_start",
        || {
            let mut f = Fixture::new();
            let source = "a".repeat(64);
            let candidate = f.operation.candidate().unwrap();
            f.operation
                .record("bounded-cutover", &json!({"version":1}))
                .unwrap();
            f.operation.attempt("stop-attempt").unwrap();
            f.operation
                .record("stop-acknowledged", &json!({"id":source}))
                .unwrap();
            f.service.close().unwrap();
            for (attempt, ack, target) in [
                ("old-rename-attempt", "old-renamed", &source),
                ("new-rename-attempt", "new-renamed", &candidate),
                ("start-attempt", "started", &candidate),
            ] {
                f.operation.attempt(attempt).unwrap();
                let mut fresh = DeploymentService::capture(Path::new("/tmp/deployment")).unwrap();
                let error = fresh.rollback(&f.operation.plan.operation).err().unwrap();
                assert_eq!(error.code(), "DEPLOYMENT_FORWARD_EFFECT_UNSETTLED");
                assert_eq!(error.detail().unwrap()["effect"], attempt);
                assert!(!f.operation.exists("rollback-attempt"));
                assert!(f.port.posts().is_empty());
                fresh.close().unwrap();
                f.operation.record(ack, &json!({"id":target})).unwrap();
            }
            assert_eq!(f.operation.unsettled_forward_effect().unwrap(), None);
            f.close();
        },
    );
}

#[test]
fn a_new_process_fences_both_rollback_and_retained_activation_after_an_unacknowledged_stop() {
    crate::test_namespace::run(
        "service::apply::live_backup::tests::a_new_process_fences_both_rollback_and_retained_activation_after_an_unacknowledged_stop",
        || {
            let mut f = Fixture::new();
            f.operation
                .record("bounded-cutover", &json!({"version":1}))
                .unwrap();
            f.operation.attempt("stop-attempt").unwrap();
            f.service.close().unwrap();
            let mut fresh = DeploymentService::capture(Path::new("/tmp/deployment")).unwrap();
            let id = &f.operation.plan.operation;
            for result in [
                fresh.rollback(id),
                fresh.activate_retained(id),
                fresh.apply(id),
            ] {
                let error = result.err().unwrap();
                assert_eq!(error.code(), "DEPLOYMENT_FORWARD_EFFECT_UNSETTLED");
                assert_eq!(error.detail().unwrap()["effect"], "stop-attempt");
            }
            assert_eq!(
                f.operation.status().unwrap().stage,
                "FORWARD_EFFECT_UNSETTLED"
            );
            assert!(f.port.posts().is_empty());
            assert!(!f.operation.exists("rollback-attempt"));
            fresh.close().unwrap();
            f.close();
        },
    );
}
