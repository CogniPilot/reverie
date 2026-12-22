use super::*;
use reverie_contracts::{docker_worker_selection::digest_value, js_json};

fn scope() -> Scope {
    Scope {
        image: format!("sha256:{}", "a".repeat(64)),
        manifest: "c".repeat(64),
        box_id: "b".repeat(64),
        move_id: "fixture-move".into(),
        employee: "fixture-worker".into(),
        original: "d".repeat(64),
        user: "1000:100".into(),
        home: "/fixture/worker".into(),
        account: Some("/fixture/account".into()),
    }
}

fn image() -> Value {
    let scope = scope();
    json!([{"Id": scope.image, "Config": {
        "Env": ["PATH=/image/bin", "NODE_OPTIONS=untrusted", "ANTHROPIC_API_KEY=synthetic",
            "LD_SHOW_AUXV=1", "READ_ONLY_ALREADY_UNSET"],
        "Labels": {CLIENT_LABEL: scope.manifest, "synthetic.label": "retained", PLAN_SOURCE_READ_LABEL: "v1", INIT_LABEL: "v1"},
        "Volumes": null,
    }}])
}

fn fixed() -> Configuration {
    Configuration::from_inspection(scope(), &image().to_string()).unwrap()
}

#[test]
fn retains_the_holder_configuration_digest_and_environment_order() {
    let fixed = fixed();
    let raw = js_json::parse_unique(&fixed.value().to_string(), 48).unwrap();
    assert_eq!(
        digest_value(&raw),
        "42d998b85dc9680cae296e1db7b4cc70bf8275657c44e2981a61d5ee05a904c2"
    );
    assert_eq!(
        &fixed.value()["Env"].as_array().unwrap()[..5],
        [
            json!("PATH=/bin"),
            json!("NODE_OPTIONS"),
            json!("ANTHROPIC_API_KEY"),
            json!("LD_SHOW_AUXV"),
            json!("READ_ONLY_ALREADY_UNSET"),
        ]
    );
    assert_eq!(fixed.manifest(), scope().manifest);
    assert_eq!(fixed.labels()["synthetic.label"], "retained");
}

#[test]
fn refuses_a_changed_worker_image_and_unadvertised_reader_version() {
    let mut observed = image();
    let refusal = |value: &Value| Configuration::from_inspection(scope(), &value.to_string()).err();
    observed[0]["Config"]["Volumes"] = json!({"/hidden": {}});
    assert_eq!(
        refusal(&observed),
        Some("DOCKER_PLAN_SOURCE_HOLDER_IMAGE_VOLUMES")
    );
    observed = image();
    observed[0]["Config"]["Env"] = json!(["PATH=/one", "PATH=/two"]);
    assert_eq!(refusal(&observed), Some(IMAGE));
    observed = image();
    observed[0]["Config"]["Labels"][PLAN_SOURCE_READ_LABEL] = json!("future");
    assert_eq!(
        refusal(&observed),
        Some("DOCKER_PLAN_SOURCE_READ_UNSUPPORTED")
    );
    observed[0]["Config"]["Labels"]
        .as_object_mut()
        .unwrap()
        .remove(PLAN_SOURCE_READ_LABEL);
    assert_eq!(
        refusal(&observed),
        Some("DOCKER_PLAN_SOURCE_READ_UNSUPPORTED")
    );
    observed = image();
    observed[0]["Config"]["Labels"]
        .as_object_mut()
        .unwrap()
        .remove(INIT_LABEL);
    assert_eq!(
        refusal(&observed),
        Some("DOCKER_PLAN_INIT_PROBE_UNSUPPORTED")
    );
    observed[0]["Config"]["Labels"][INIT_LABEL] = json!("v2");
    assert_eq!(
        refusal(&observed),
        Some("DOCKER_PLAN_INIT_PROBE_UNSUPPORTED")
    );
    observed[0]["Config"]["Labels"][CLIENT_LABEL] = json!("changed");
    assert_eq!(refusal(&observed), Some(IMAGE));
}

fn observed(fixed: &Configuration, id: &ContainerId) -> Value {
    let mut config = fixed.value().clone();
    let root = config.as_object_mut().unwrap();
    let image = root.remove("Image").unwrap();
    let mut host = root.remove("HostConfig").unwrap();
    host["RestartPolicy"]["MaximumRetryCount"] = json!(0);
    let mounts = host["Mounts"].as_array().unwrap()
        .iter()
        .map(|bind| json!({
            "Type": "bind", "Source": bind["Source"], "Destination": bind["Target"], "RW": false,
        }))
        .collect::<Vec<_>>();
    json!([{
        "Id": id.as_str(), "Image": image, "Config": config, "HostConfig": host, "Mounts": mounts,
        "State": {"Status":"running"}
    }])
}

#[test]
fn reader_inspection_rechecks_exact_mounts_and_containment() {
    let fixed = fixed();
    let id = ContainerId::parse(&"e".repeat(64)).unwrap();
    let mut wire = observed(&fixed, &id);
    let state = |wire: &Value| fixed.observed_state(&id, &wire.to_string());
    assert_eq!(state(&wire), Ok(json!({"Status": "running"})));
    wire[0]["Mounts"][0]["RW"] = json!(true);
    assert_eq!(state(&wire), Err("DOCKER_IDENTITY_HELPER_HOME_CHANGED"));
    wire = observed(&fixed, &id);
    wire[0]["HostConfig"]["Mounts"][1]["BindOptions"]["NonRecursive"] = json!(false);
    assert_eq!(state(&wire), Err(CONFIG));
    wire = observed(&fixed, &id);
    wire[0]["HostConfig"]["Tmpfs"] = json!({"/home/agent": "rw"});
    assert_eq!(state(&wire), Err("DOCKER_IDENTITY_HELPER_SECURITY_CHANGED"));
    wire = observed(&fixed, &id);
    wire[0]["Config"]["Healthcheck"]["Test"] = json!(["CMD", "/bin/sleep"]);
    assert_eq!(state(&wire), Err(CONFIG));
}

fn account(id: &ContainerId, env: &[&str], mounts: &[Value]) -> Result<String, &'static str> {
    retained_account_mount(
        id,
        "anthropic",
        &json!([{
            "Id": id.as_str(), "Config": {"Env": env}, "Mounts": mounts,
        }])
        .to_string(),
    )
}

#[test]
fn account_resolution_uses_one_provider_setting_and_the_deepest_real_bind() {
    let id = ContainerId::parse(&scope().original).unwrap();
    let env = [
        "CODEX_HOME=/unrelated",
        "CLAUDE_CONFIG_DIR=/provider/tenant/claude",
    ];
    let parent = json!({"Type": "bind", "Source": "/fixture/parent", "Destination": "/provider"});
    let inner =
        json!({"Type": "bind", "Source": "/fixture/tenant", "Destination": "/provider/tenant"});
    assert_eq!(
        account(&id, &env, &[parent.clone(), inner.clone()]),
        Ok("/fixture/tenant/claude".into())
    );
    let nested =
        json!({"Type": "volume", "Source": "/fixture/hidden", "Destination": "/provider/tenant"});
    assert!(account(&id, &env, &[parent.clone(), nested]).is_err());
    assert!(account(&id, &env, &[inner.clone(), inner]).is_err());
    assert!(
        account(
            &id,
            &[
                "CLAUDE_CONFIG_DIR=/provider/a",
                "CLAUDE_CONFIG_DIR=/provider/b"
            ],
            std::slice::from_ref(&parent)
        )
        .is_err()
    );
    assert_eq!(
        account(&id, &["CLAUDE_CONFIG_DIR=/provider/../escape"], &[parent]),
        Err(PATH)
    );
}

fn running_cursor(configuration: &Configuration, id: &ContainerId) -> String {
    use reverie_contracts::plan_move_transition::{ReaderJournal, ReaderState};
    use reverie_core::plan_move::source::Init;

    let initial = initial_cursor();
    let mut journal = ReaderJournal::parse(
        &initial.to_string(),
        &scope().box_id,
        &configuration.value().to_string(),
    )
    .unwrap();
    for phase in [
        ReaderState::CreateIssued(None),
        ReaderState::Created(id.clone()),
        ReaderState::StartIssued(id.clone()),
    ] {
        journal.publish(phase).unwrap();
    }
    journal
        .publish(ReaderState::Running(
            id.clone(),
            Init {
                pid: 51,
                start_ticks: "71".into(),
            },
        ))
        .unwrap()
        .after
}

struct ReadFixture<'a> {
    config: &'a Configuration,
    id: ContainerId,
    access: std::cell::RefCell<Vec<&'static str>>,
    withdraw: bool,
}

impl ReadFixture<'_> {
    fn dispatch(
        &self,
        request: crate::plan_source_reader::engine::Transport,
    ) -> Result<Option<String>, &'static str> {
        use crate::plan_source_reader::engine::Transport;
        let mut access = self.access.borrow_mut();
        let wire = match request {
            Transport::Run(args)
                if args.starts_with(&["container".to_owned(), "inspect".to_owned()]) =>
            {
                assert_eq!(args[2], self.id.as_str());
                let mut wire = observed(self.config, &self.id);
                wire[0]["State"] = json!({
                    "Status": "running", "Running": true,
                    "Pid": 51, "Restarting": false, "Paused": false, "Dead": false,
                });
                Some(wire.to_string())
            }
            Transport::Run(args) if args.last().is_some_and(|arg| arg == "observe-init") => {
                Some(r#"{"startTicks":"71"}"#.into())
            }
            Transport::Run(args) => {
                assert_eq!(args[1], self.id.as_str());
                assert_eq!(args[4], "plan-source-read");
                assert_eq!(args[6], scope().manifest);
                access.push("native");
                Some(r#"{"synthetic":true}"#.into())
            }
            Transport::CheckHome => {
                if self.withdraw && access.contains(&"native") {
                    return Err("source changed");
                }
                access.push("home");
                None
            }
            Transport::CheckAccount => {
                access.push("account");
                None
            }
            _ => panic!("a source reader must not publish or mutate during a private read"),
        };
        Ok(wire)
    }
}

fn home_arguments() -> Vec<String> {
    [
        "home",
        "12",
        "13",
        "anthropic",
        "legacy",
        "",
        "",
        "",
        "",
        "",
        "",
        "",
        "",
    ]
    .map(str::to_owned)
    .to_vec()
}

#[tokio::test]
async fn the_fixed_native_exec_keeps_both_custody_checks_and_withholds_a_revoked_reply() {
    use crate::plan_source_reader::{Failure, engine::Engine};
    let config = fixed();
    let engine = Engine::new(&config);
    let mut fixture = ReadFixture {
        config: &config,
        id: ContainerId::parse(&"e".repeat(64)).unwrap(),
        access: Default::default(),
        withdraw: false,
    };
    let cursor = running_cursor(&config, &fixture.id);
    let result = engine
        .read(&cursor, home_arguments(), |request| {
            std::future::ready(fixture.dispatch(request))
        })
        .await
        .unwrap();
    assert_eq!(result, r#"{"synthetic":true}"#);
    assert_eq!(
        *fixture.access.borrow(),
        ["home", "account", "native", "home", "account"]
    );
    fixture.withdraw = true;
    fixture.access.borrow_mut().clear();
    let result = engine
        .read(&cursor, home_arguments(), |request| {
            std::future::ready(fixture.dispatch(request))
        })
        .await;
    assert!(matches!(result, Err(Failure::Effect("source changed"))));
    assert_eq!(*fixture.access.borrow(), ["home", "account", "native"]);
}

#[tokio::test]
async fn invalid_arguments_issue_no_effects() {
    use crate::plan_source_reader::{Failure, engine::Engine};
    let config = fixed();
    let engine = Engine::new(&config);
    let fixture = ReadFixture {
        config: &config,
        id: ContainerId::parse(&"e".repeat(64)).unwrap(),
        access: Default::default(),
        withdraw: false,
    };
    let cursor = running_cursor(&config, &fixture.id);
    let invalid = engine
        .read(&cursor, vec!["shell".into()], |request| {
            std::future::ready(fixture.dispatch(request))
        })
        .await;
    assert!(matches!(
        invalid,
        Err(Failure::Evidence("DOCKER_PLAN_SOURCE_READ_ARGUMENTS"))
    ));
    assert!(fixture.access.borrow().is_empty());
}

fn initial_cursor() -> Value {
    let scope = scope();
    json!({
        "sourceStop": {"phase":"closed","sourceContainerId":scope.original},
        "seed":{
            "moveId":scope.move_id,
            "source":{"binding":{"containerId":scope.original},
                "record":{"employeeId":scope.employee,
                    "destination":{"containerId":scope.original,"home":{"source":scope.home}}}},
            "target":{"workerImage":{"imageId":scope.image,"clientManifestDigest":scope.manifest}},
        },
    })
}

#[tokio::test]
async fn a_configuration_for_another_source_cannot_issue_create_on_the_same_image() {
    use crate::plan_source_reader::{Action, Failure, engine::Engine};

    let fixed = fixed();
    let engine = Engine::new(&fixed);
    for (field, replacement) in [
        ("/seed/moveId", "other-plan"),
        ("/seed/source/record/employeeId", "other-employee"),
        ("/seed/source/binding/containerId", "other-container"),
        (
            "/seed/source/record/destination/home/source",
            "/fixture/other-home",
        ),
        (
            "/seed/target/workerImage/clientManifestDigest",
            "other-manifest",
        ),
        ("/sourceStop/sourceContainerId", "other-container"),
    ] {
        let mut cursor = initial_cursor();
        *cursor.pointer_mut(field).unwrap() = json!(replacement);
        let result = engine
            .lifecycle(
                Action::Open,
                &cursor.to_string(),
                |_| -> std::future::Ready<Result<Option<String>, &'static str>> {
                    panic!(
                        "a binding mismatch must precede every custody, journal and Engine effect"
                    );
                },
            )
            .await;
        assert!(matches!(
            result,
            Err(Failure::Evidence(
                "DOCKER_PLAN_SOURCE_HOLDER_CURSOR_MISMATCH"
            ))
        ));
    }
}
