use super::*;
use serde_json::json;
use std::{collections::VecDeque, future::ready};

const CID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const IMAGE: &str = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn expected() -> Value {
    configuration(
        &json!({
            "Config": {"User":"1000:100"},
            "Mounts": [
                {"Type":"bind","Source":"/fixture/home","Destination":"/home/agent","RW":true},
                {"Type":"bind","Source":"/fixture/nix","Destination":"/nix","RW":true}
            ],
        })
        .to_string(),
        HolderScope {
            image: IMAGE,
            operation: "move",
            employee: "employee",
            box_id: "fixture",
        },
    )
    .unwrap()
}

fn inspection(expected: &Value, pid: u32) -> Value {
    json!([{
        "Id": CID,
        "Image": IMAGE,
        "Config": {"User":expected["User"],"Entrypoint":expected["Entrypoint"],"Cmd":expected["Cmd"],"Labels":expected["Labels"]},
        "HostConfig": expected["HostConfig"],
        "Mounts": [
            {"Source":"/fixture/home","Destination":"/run/reverie-worker-home","RW":false},
            {"Source":"/fixture/nix","Destination":"/run/reverie-worker-nix","RW":false}
        ],
        "State":{"Running":pid != 0,"Pid":pid},
    }])
}

fn receipt() -> String {
    json!({
        "version":1,"purpose":"reverie-boxed-storage-observation-v1","holderStartTicks":"123",
        "home":{"dev":"4","ino":"5","uid":1000,"gid":100,"mode":448},
        "nix":{"dev":"4","ino":"6","uid":1000,"gid":100,"mode":493},
    })
    .to_string()
}

fn retry_status(attempt: u32) -> Evidence {
    if attempt == 3 {
        return Evidence::Output(receipt());
    }
    Evidence::StatusFailure {
        kind: ExecFailure::Killed,
        helper: None,
    }
}

#[test]
fn holder_configuration_keeps_the_digest_written_by_the_paired_office() {
    assert_eq!(
        reverie_contracts::docker_worker_selection::digest(&expected().to_string()).unwrap(),
        "08cd945269adfa52ab05a39e511537ed6cf9a222075131ca10074eeffafed114"
    );
}

#[test]
fn holder_inspection_refuses_extra_privilege_and_duplicate_mount_evidence() {
    let id = ContainerId::parse(CID).unwrap();
    let config = expected();
    let mut observed = inspection(&config, 88);
    assert!(inspect(&observed.to_string(), &id, &config).is_ok());
    observed[0]["Mounts"][1] = observed[0]["Mounts"][0].clone();
    assert_eq!(
        inspect(&observed.to_string(), &id, &config),
        Err("DOCKER_STORAGE_HOLDER_MOUNT_CHANGED")
    );
    let mut observed = inspection(&config, 88);
    observed[0]["HostConfig"]["PidMode"] = json!("host");
    assert_eq!(
        inspect(&observed.to_string(), &id, &config),
        Err("DOCKER_STORAGE_HOLDER_SECURITY_CHANGED")
    );
}

#[tokio::test]
async fn status_retries_are_bounded_and_use_the_same_original_holder_birth() {
    let id = ContainerId::parse(CID).unwrap();
    let config = expected();
    let mut seen = Vec::new();
    let held = read(
        &id,
        &config,
        Some(&RecordedInit {
            pid: 88,
            birth: "123".into(),
        }),
        |event| {
            ready(Ok::<_, ()>(match event {
                Effect::Inspect(_) => Evidence::Output(inspection(&config, 88).to_string()),
                Effect::Logs(_) => Evidence::Output(receipt()),
                Effect::Status {
                    arguments,
                    attempt,
                    limit,
                } => {
                    assert_eq!(
                        arguments,
                        [
                            "exec",
                            CID,
                            "/bin/reverie-docker-resources",
                            "storage-status",
                            "--holder-start",
                            "123"
                        ]
                    );
                    assert_eq!(limit, 3);
                    retry_status(attempt)
                }
                Effect::Wait(delay) => {
                    seen.push(delay);
                    Evidence::Waited
                }
            }))
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(seen, [150, 600]);
    assert_eq!(held.pid, 88);
    assert_eq!(held.value.holder_birth(), Some("123"));
}

#[tokio::test]
async fn an_engine_failure_is_not_positive_stopped_evidence() {
    let id = ContainerId::parse(CID).unwrap();
    let config = expected();
    let mut script = VecDeque::from([
        Ok(Evidence::Output(inspection(&config, 88).to_string())),
        Ok(Evidence::Output(receipt())),
        Ok(Evidence::StatusFailure {
            kind: ExecFailure::NotRunning,
            helper: None,
        }),
        Err("inspect failed"),
    ]);
    let result = read(&id, &config, None, |_| {
        ready(script.pop_front().expect("unexpected retry"))
    })
    .await;
    assert_eq!(result.err(), Some(ReadFailure::Effect("inspect failed")));
    assert!(script.is_empty());
}

#[test]
fn retry_policy_stops_for_failed_transport_and_changed_helper_identity() {
    for kind in [
        ExecFailure::Killed,
        ExecFailure::OutOfMemory,
        ExecFailure::TaskLimit,
        ExecFailure::ExecRefused,
        ExecFailure::Failed,
        ExecFailure::HelperRefused,
    ] {
        assert!(matches!(status_action(kind, None), StatusAction::Retry));
    }
    for kind in [ExecFailure::TimedOut, ExecFailure::EngineUnreachable] {
        assert!(matches!(status_action(kind, None), StatusAction::Fail));
    }
    for kind in [ExecFailure::Absent, ExecFailure::NotRunning] {
        assert!(matches!(status_action(kind, None), StatusAction::Inspect));
    }
    assert!(matches!(
        status_action(
            ExecFailure::HelperRefused,
            Some("BOXED_STORAGE_HOLDER_CHANGED")
        ),
        StatusAction::Replaced
    ));
}
