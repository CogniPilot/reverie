use super::*;
use reverie_contracts::boxed_provider::{ENVIRONMENT, HookMode, Namespace};
use reverie_core::ids::{NativeOperationId, ProfileSessionId};
use serde_json::{Value, json};
use std::{cell::Cell, collections::VecDeque, fs, time::Duration};

pub(super) fn worker() -> BoxedProviderTarget {
    let binding = WorkerBinding {
        employee_id: "10000000-0000-4000-8000-000000000001".to_owned(),
        session_id: "20000000-0000-4000-8000-000000000002".to_owned(),
        session_generation: 3,
        owner: None,
        credential_id: "30000000-0000-4000-8000-000000000003".to_owned(),
        container_id: "a".repeat(64),
    };
    let probe = Probe {
        session: ProfileSessionId::parse(&binding.session_id).unwrap(),
        operation: NativeOperationId::parse("40000000-0000-4000-8000-000000000004").unwrap(),
        hooks: HookMode::Generation,
        namespace: Namespace::Session,
    };
    let image = WorkerImageId::parse(&format!("sha256:{}", "b".repeat(64))).unwrap();
    let home = serde_json::from_value(
        json!({"type":"bind","source":"/worker-home","destination":"/home/agent","readWrite":true}),
    )
    .unwrap();
    BoxedProviderTarget::new(&binding, image, "fixture", probe, home).unwrap()
}

pub(super) fn container(target: &BoxedProviderTarget) -> Value {
    json!({
        "Id": target.container.as_str(), "Image": target.image.as_str(),
        "Mounts":[{"Type":"bind","Source":"/worker-home","Destination":"/home/agent","RW":true}],
        "Privileged":false,
        "Labels": {
            "reverie.boxed.instance": "fixture", "reverie.boxed.employee": target.employee,
            "reverie.boxed.session": target.probe.session.as_str(), "reverie.boxed.operation": target.probe.operation.as_str(),
            "reverie.boxed.generation": "3", "org.reverie.worker-provider-probe":"v1"
        },
        "State": {"Status":"running", "Pid":399, "Running":true, "Paused":false,
            "Restarting":false,"Dead":false,"StartedAt":"original-start","Health":{"Status":"healthy"}}
    })
}

pub(super) fn pane(generation: &str) -> String {
    json!({"paneId":"%2", "panePid":22, "paneStartTicks":"1001",
        "hooks":{"kind":"generation","generation":generation}})
    .to_string()
}

#[test]
fn fixed_read_uses_the_packaged_socket_and_rechecks_process_and_provider() {
    let target = worker();
    let original = container(&target);
    let mut later = original.clone();
    later["State"]["Health"]["Status"] = json!("unhealthy");
    let mut wire = VecDeque::from([
        (Read::Inspect, original.to_string()),
        (Read::Pane, pane("first")),
        (Read::Inspect, later.to_string()),
        (Read::Pane, pane("first")),
        (Read::Inspect, later.to_string()),
    ]);
    let held = observe(
        &target,
        |read| {
            let (expected, wire) = wire.pop_front().unwrap();
            assert_eq!(read, expected);
            let args = read.arguments(&target);
            assert_eq!(args[0], "--host");
            assert_eq!(args[1], HOST);
            if read == Read::Pane {
                assert_eq!(args[2], "exec");
                assert_eq!(args[3 + 2 * ENVIRONMENT.len()], target.container.as_str());
                assert_eq!(
                    args[4 + 2 * ENVIRONMENT.len()],
                    reverie_contracts::boxed_provider::PROGRAM
                );
                assert_eq!(
                    args[6 + 2 * ENVIRONMENT.len()],
                    "--runtime-namespace=session-v1"
                );
                assert_eq!(args[7 + 2 * ENVIRONMENT.len()], "observe");
            }
            Ok(wire)
        },
        || true,
    )
    .unwrap();
    assert_eq!(held.pane.pid, 22);
    assert!(wire.is_empty());
}

#[test]
fn refuses_a_replaced_container_or_hook_generation_before_confirming_presence() {
    let target = worker();
    let original = container(&target);
    let mut changed = original.clone();
    changed["State"]["StartedAt"] = json!("replacement-start");
    let mut rounds = VecDeque::from([original.to_string(), pane("first"), changed.to_string()]);
    assert!(observe(&target, |_| Ok(rounds.pop_front().unwrap()), || true).is_err());
    assert!(rounds.is_empty());
    let mut rounds = VecDeque::from([
        original.to_string(),
        pane("first"),
        original.to_string(),
        pane("second"),
    ]);
    assert!(observe(&target, |_| Ok(rounds.pop_front().unwrap()), || true).is_err());
    assert!(rounds.is_empty());
}

#[test]
fn withholds_a_read_when_the_pane_changes_and_refuses_changed_home() {
    let target = worker();
    let original = container(&target);
    let mut changed = original.clone();
    changed["Mounts"][0]["Source"] = json!("/different-home");
    assert!(target.inspect(&changed.to_string()).is_err());
    let mut changed = original.clone();
    changed["Mounts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"Destination":"/run/reverie-engine/docker.sock"}));
    assert!(target.inspect(&changed.to_string()).is_err());
    let mut rounds = VecDeque::from([
        original.to_string(),
        pane("first"),
        original.to_string(),
        pane("second"),
    ]);
    let read = Cell::new(false);
    let result = observe_read(
        &target,
        |_| Ok(rounds.pop_front().unwrap()),
        || true,
        |_, _| {
            read.set(true);
            "scoped receipt"
        },
    );
    assert!(read.get());
    assert!(result.is_err());
}

#[test]
fn foreign_unavailable_and_revoked_selections_never_dispatch_a_pane_query() {
    let target = worker();
    let mut foreign = container(&target);
    foreign["Labels"]["reverie.boxed.operation"] = json!("foreign");
    assert!(
        observe(
            &target,
            |read| {
                assert_eq!(read, Read::Inspect);
                Ok(foreign.to_string())
            },
            || true
        )
        .is_err()
    );
    let live = Cell::new(true);
    assert!(
        observe(
            &target,
            |read| {
                assert_eq!(read, Read::Inspect);
                live.set(false);
                Ok(container(&target).to_string())
            },
            || live.get()
        )
        .is_err()
    );
    let mut unsupported = container(&target);
    unsupported["Labels"][PROBE_LABEL] = Value::Null;
    assert!(target.inspect(&unsupported.to_string()).is_err());
}

#[test]
fn runs_the_bounded_reads_through_the_installed_engine_supervisor() {
    let tree = super::super::tests::Tree::new();
    let target = worker();
    fs::write(
        tree.root.join("container.json"),
        container(&target).to_string(),
    )
    .unwrap();
    fs::write(tree.root.join("pane.json"), pane("first")).unwrap();
    let observer = PackagedBoxedObserver {
        engine: tree.engine("boxed-provider-engine"),
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let current = observer
        .observe(&target, deadline, &CancellationToken::new(), || true)
        .unwrap();
    assert_eq!(current.pane.id, "%2");
    assert_eq!(
        fs::read_to_string(tree.root.join("queries")).unwrap(),
        "inspect\npane\ninspect\npane\ninspect\n"
    );
    observer.close(deadline).unwrap();
}
