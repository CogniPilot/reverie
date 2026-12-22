use super::*;
use serde_json::{Value, json};
use std::{cell::RefCell, collections::VecDeque, future::ready};

mod stop;
const MANIFEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CONTAINER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const OPERATION: &str = "22222222-2222-4222-8222-222222222222";

fn state(pid: u32) -> String {
    let running = pid > 0;
    json!({
        "Pid": pid, "Running": running, "Paused": false, "Restarting": false, "Dead": false,
        "Status": if running { "running" } else { "exited" }, "ExitCode": 0,
    })
    .to_string()
}

fn installed() -> String {
    format!(
        "{{\"version\":1,\"purpose\":\"reverie-worker-client-readback-v1\",\"manifestDigest\":\"{MANIFEST}\",\"entrySha256\":\"{MANIFEST}\",\"filesChecked\":4,\"nodeMajor\":22,\"ownerUid\":0}}\n"
    )
}

type Step = (Effect, Result<Readback, &'static str>);

async fn run(
    force: bool,
    steps: impl IntoIterator<Item = Step>,
) -> Result<Value, Failure<&'static str>> {
    let mut steps: VecDeque<_> = steps.into_iter().collect();
    let result = capture(force, MANIFEST, |action| {
        let (expected, reply) = steps.pop_front().expect("unexpected read");
        assert_eq!(action, expected);
        ready(reply)
    })
    .await;
    assert!(steps.is_empty());
    result.map(|observation| serde_json::to_value(observation).unwrap())
}

fn read(effect: Effect, output: impl Into<String>) -> Step {
    let wire = output.into();
    let reply = if effect == Effect::Inspect {
        Readback::Inspection(wire)
    } else {
        Readback::Text(wire)
    };
    (effect, Ok(reply))
}

fn running(provider: Step) -> [Step; 4] {
    [
        read(Effect::Inspect, state(500)),
        read(Effect::WorkerClient, installed()),
        read(Effect::Init, r#"{"startTicks":"830"}"#),
        provider,
    ]
}

#[tokio::test]
async fn an_idle_report_only_counts_for_the_same_running_incarnation() {
    for (birth, activity) in [
        ("830", PlanActivity::Idle),
        ("830", PlanActivity::Unconfirmed),
        ("831", PlanActivity::Idle),
    ] {
        let evidence = Readback::PlanActivity(LiveActivity {
            pane: r#"{"pane":"%3"}"#.into(),
            activity,
        });
        let mut steps = running((Effect::Provider, Ok(evidence)))
            .into_iter()
            .chain([
                read(Effect::Inspect, state(500)),
                read(Effect::Init, format!(r#"{{"startTicks":"{birth}"}}"#)),
            ]);
        let outcome = capture(true, MANIFEST, |effect| {
            let (expected, reply) = steps.next().unwrap();
            assert_eq!(effect, expected);
            ready(reply)
        })
        .await;
        if birth == "831" {
            assert!(matches!(outcome, Err(Failure::Refused)));
            continue;
        }
        let Observation::Running { provider, .. } = outcome.unwrap() else {
            panic!("expected a running source");
        };
        assert_eq!(provider.confirmed_idle(), activity == PlanActivity::Idle);
        assert!(
            serde_json::to_value(provider)
                .unwrap()
                .get("activity")
                .is_none()
        );
    }
}

#[tokio::test]
async fn the_confirmed_source_uses_both_pid_and_incarnation_with_a_verified_capsule() {
    let descriptor = r#"{"pane":"%3"}"#;
    let seen = run(
        false,
        running(read(Effect::Provider, descriptor))
            .into_iter()
            .chain([
                read(Effect::Inspect, state(500)),
                read(Effect::Init, r#"{"startTicks":"830"}"#),
            ]),
    )
    .await
    .unwrap();
    assert_eq!(
        seen,
        json!({
            "kind": "running", "init": {"pid": 500, "startTicks": "830"},
            "provider": {"kind": "observed", "viewDigest": digest(descriptor).unwrap()}
        })
    );
    assert!(matches!(
        run(
            true,
            [
                read(Effect::Inspect, state(500)),
                read(
                    Effect::WorkerClient,
                    installed().replace(MANIFEST, &"b".repeat(64))
                ),
            ]
        )
        .await,
        Err(Failure::Client(_))
    ));
}

#[tokio::test]
async fn force_admits_an_absent_view_but_never_a_failed_effect_or_changed_process() {
    let unavailable = || (Effect::Provider, Ok(Readback::ProviderUnavailable));
    let cooperative = run(false, running(unavailable())).await.unwrap();
    assert_eq!(cooperative["kind"], "provider-unavailable");
    assert!(matches!(
        run(true, running((Effect::Provider, Err("revoked")))).await,
        Err(Failure::Effect("revoked"))
    ));
    for (pid, birth) in [(500, 830), (501, 830), (500, 831)] {
        let result = run(
            true,
            running(unavailable()).into_iter().chain([
                read(Effect::Inspect, state(pid)),
                read(Effect::Init, format!("{{\"startTicks\":\"{birth}\"}}")),
            ]),
        )
        .await;
        if pid == 500 && birth == 830 {
            assert_eq!(result.unwrap()["provider"]["kind"], "unobserved");
        } else {
            assert!(matches!(result, Err(Failure::Refused)));
        }
    }
}

#[tokio::test]
async fn a_stopped_source_needs_force_and_equal_terminal_state() {
    let terminal = state(0);
    let different = terminal.replace("\"ExitCode\":0", "\"ExitCode\":1");
    for (force, last) in [
        (true, terminal.clone()),
        (false, terminal.clone()),
        (true, different),
    ] {
        let result = run(
            force,
            [
                read(Effect::Inspect, &terminal),
                read(Effect::Inspect, &last),
            ],
        )
        .await;
        if force && last == terminal {
            assert_eq!(
                result.unwrap(),
                json!({"kind": "stopped", "terminalStateDigest": digest(&last).unwrap()})
            );
        } else {
            assert!(matches!(result, Err(Failure::Refused)));
        }
    }
}

fn target() -> EngineSource {
    target_for(&engine_row())
}

fn target_for(engine: &Value) -> EngineSource {
    EngineSource::new(
        Scope {
            container: CONTAINER.into(),
            image: format!("sha256:{MANIFEST}"),
            operation: OPERATION.into(),
            session: SESSION.into(),
            employee: "casey".into(),
            generation: "3".into(),
            deployment: "synthetic".into(),
            box_id: MANIFEST.into(),
            manifest: MANIFEST.into(),
        },
        &retained_for(engine),
    )
    .unwrap()
}

fn retained_for(engine: &Value) -> String {
    use reverie_contracts::{
        boxed_worker_fingerprint::{Inspection, Subject},
        js_json,
    };
    let inspection = Inspection::read(&engine[0].to_string()).unwrap();
    let retained = inspection
        .original(&Subject {
            employee: "casey",
            session: SESSION,
            deployment: "synthetic",
            boxed: true,
        })
        .unwrap();
    let mut wire = String::new();
    js_json::stringify(&retained, &mut wire);
    wire
}

fn engine_row() -> Value {
    json!([{
        "Id": CONTAINER, "Image": format!("sha256:{MANIFEST}"), "Config": {
            "User": "1000:100", "Env": ["HOME=/home/agent"], "Labels": {
                "reverie.boxed.instance": "synthetic", "reverie.boxed.box": MANIFEST,
                "reverie.boxed.employee": "casey", "reverie.boxed.session": SESSION,
                "reverie.boxed.operation": OPERATION, "reverie.boxed.generation": "3",
                "org.reverie.worker-client.manifest": MANIFEST, "org.reverie.worker-plan-init-probe": "v1",
            },
        },
        "HostConfig": { "Privileged": false, "AutoRemove": false, "OomKillDisable": null, "RestartPolicy": {"Name": "no", "MaximumRetryCount": 0} },
        "Mounts": [{"Destination": "/home/agent", "Type": "bind", "Source": "/managed/home", "RW": true},
            {"Destination": "/scratch/a&b", "Type": "bind", "Source": "/managed/scratch", "RW": true}],
        "State": serde_json::from_str::<Value>(&state(500)).unwrap(),
    }])
}

#[tokio::test]
async fn the_native_source_port_only_sends_fixed_reads_and_uses_the_labelled_probe() {
    let commands = RefCell::new(Vec::new());
    let result = target()
        .observe(true, |action, args| {
            commands.borrow_mut().push((action, args));
            ready(Ok::<_, ()>(match action {
                CommandRead::Image => panic!("paired observations qualify images separately"),
                CommandRead::Inspect => Some(engine_row().to_string().replace('&', "\\u0026")),
                CommandRead::WorkerClient => Some(installed()),
                CommandRead::NativeInit => Some(r#"{"startTicks":"830"}"#.to_owned()),
                CommandRead::Provider => None,
            }))
        })
        .await
        .unwrap();
    assert!(matches!(result, Observation::Running { init, .. } if init.pid == 500));
    let commands = commands.into_inner();
    assert_eq!(commands[0].1, ["container", "inspect", CONTAINER]);
    assert_eq!(
        commands[1].1,
        [
            "exec",
            CONTAINER,
            reverie_worker_client_manifest::ENTRY,
            "worker-client",
            "status",
            "--expected-digest",
            MANIFEST
        ]
    );
    for i in [2, 5] {
        let args = &commands[i].1;
        assert_eq!(args[0], "exec");
        assert_eq!(
            args[args.len() - 3..],
            [
                CONTAINER,
                reverie_contracts::boxed_provider::PROGRAM,
                "observe-init"
            ]
        );
        assert!(
            args.windows(2)
                .any(|option| option == ["--env", "LD_SHOW_AUXV"])
        );
    }
}

#[tokio::test]
async fn a_changed_engine_or_mount_never_reaches_any_guest_read() {
    let mutations = [
        ("/0/Id", json!(MANIFEST)),
        ("/0/Config/Labels/reverie.boxed.generation", json!("4")),
        ("/0/Config/User", json!("0:100")),
        ("/0/HostConfig/RestartPolicy/Name", json!("always")),
        ("/0/HostConfig/AutoRemove", json!(true)),
        ("/0/Mounts/0/Source", json!("/different/home")),
        ("/0/Config/Env/0", json!("HOME=/different/home")),
        (
            "/0/Mounts/0/Destination",
            json!("/opt/./reverie-worker-tools"),
        ),
        ("/0/Mounts/0/Destination", json!("/proc/1/stat")),
        ("/0/Mounts/0/Destination", json!("/")),
    ];
    for (field, value) in mutations {
        let mut row = engine_row();
        *row.pointer_mut(field).unwrap() = value;
        let result = target()
            .observe(true, |action, _| {
                assert_eq!(action, CommandRead::Inspect);
                ready(Ok::<_, ()>(Some(row.to_string())))
            })
            .await;
        assert!(
            matches!(result, Err(Failure::Effect(EngineSourceError::Inspection))),
            "{field}"
        );
    }
}

#[tokio::test]
async fn the_native_init_capability_is_required_before_any_guest_read() {
    const LABEL: &str = "org.reverie.worker-plan-init-probe";
    let mut unknown = engine_row();
    unknown[0]["Config"]["Labels"][LABEL] = json!("v2");
    let result = target_for(&unknown)
        .observe(true, |action, _| {
            assert_eq!(action, CommandRead::Inspect);
            ready(Ok::<_, ()>(Some(unknown.to_string())))
        })
        .await;
    assert!(matches!(
        result,
        Err(Failure::Effect(EngineSourceError::UnsupportedProbe))
    ));

    let mut unlabeled = engine_row();
    unlabeled[0]["Config"]["Labels"]
        .as_object_mut()
        .unwrap()
        .remove(LABEL);
    let result = target_for(&unlabeled)
        .observe(true, |action, _| {
            assert_eq!(action, CommandRead::Inspect);
            ready(Ok::<_, ()>(Some(unlabeled.to_string())))
        })
        .await;
    assert!(matches!(
        result,
        Err(Failure::Effect(EngineSourceError::UnsupportedProbe))
    ));

    let inspections = RefCell::new(VecDeque::from([
        engine_row().to_string(),
        unlabeled.to_string(),
    ]));
    let result = target()
        .observe(true, |action, _| {
            ready(Ok::<_, ()>(match action {
                CommandRead::Image => panic!("paired observations qualify images separately"),
                CommandRead::Inspect => inspections.borrow_mut().pop_front(),
                CommandRead::WorkerClient => Some(installed()),
                CommandRead::NativeInit => {
                    assert_eq!(inspections.borrow().len(), 1);
                    Some(r#"{"startTicks":"830"}"#.to_owned())
                }
                CommandRead::Provider => None,
            }))
        })
        .await;
    assert!(matches!(
        result,
        Err(Failure::Effect(EngineSourceError::Inspection))
    ));
}

#[tokio::test]
async fn preview_confirms_the_pinned_image_before_any_source_read() {
    let image = format!("sha256:{MANIFEST}");
    let mut row = engine_row();
    row[0]["State"] = serde_json::from_str(&state(0)).unwrap();
    let container_wire = row.to_string();
    for label in [MANIFEST, "wrong-manifest"] {
        let actions = RefCell::new(Vec::new());
        let image_wire = json!([{"Id":image,"Config":{"Labels":{
            "org.reverie.worker-client.manifest":label
        }}}])
        .to_string();
        let image_args = ["image", "inspect", image.as_str()];
        let inspect_args = ["container", "inspect", CONTAINER];
        let result = target()
            .preview(
                |action, arguments| {
                    actions.borrow_mut().push(action);
                    let (expected, wire) = match action {
                        CommandRead::Image => (image_args, &image_wire),
                        CommandRead::Inspect => (inspect_args, &container_wire),
                        _ => panic!("a stopped preview must never enter the guest"),
                    };
                    assert_eq!(arguments, expected);
                    ready(Ok::<_, ()>(Some(wire.clone())))
                },
                || async { panic!("a stopped preview must never examine the pane") },
            )
            .await;
        let actions = actions.into_inner();
        if label == MANIFEST {
            assert!(matches!(result, Ok(Observation::Stopped { .. })));
            assert_eq!(
                actions,
                [
                    CommandRead::Image,
                    CommandRead::Inspect,
                    CommandRead::Inspect
                ]
            );
        } else {
            assert!(matches!(result, Err(Failure::Refused)));
            assert_eq!(actions, [CommandRead::Image]);
        }
    }
}
