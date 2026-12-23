use super::*;
use reverie_contracts::{
    boxed_provider::{DecisionSelection, HookMode, Hooks, OriginalDecision, Pane},
    docker_worker_selection::digest,
};
use reverie_core::provider_hooks::Generation;
use serde_json::{Value as Json, json};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
};

const EMPLOYEE: &str = "11111111-1111-4111-8111-111111111111";
const SESSION: &str = "22222222-2222-4222-8222-222222222222";
const OPERATION: &str = "33333333-3333-4333-8333-333333333333";
const CREDENTIAL: &str = "44444444-4444-4444-8444-444444444444";
const CONTAINER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct Fixture {
    root: PathBuf,
    company: Json,
    state: Json,
    binding: WorkerBinding,
}

impl Fixture {
    fn new() -> Self {
        Self::for_provider("codex", StockProvider::Codex)
    }

    fn for_provider(mode: &str, provider: StockProvider) -> Self {
        let name = crate::worker_storage::instruction_temporary_name().unwrap();
        let root = std::env::temp_dir().join(format!("rws-{name}"));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let image = format!("sha256:{}", "b".repeat(64));
        let destination = json!({"imageId":image,"containerId":CONTAINER,"home":{"source":"/store/laptop-home","destination":"/home/agent","readWrite":true,"type":"bind"}});
        let policy = json!({"pool":{"minimum":1,"maximum":8}});
        let mut fixture = Self {
            root,
            binding: WorkerBinding {
                employee_id: EMPLOYEE.into(),
                session_id: SESSION.into(),
                session_generation: 5,
                owner: None,
                container_id: CONTAINER.into(),
                credential_id: CREDENTIAL.into(),
            },
            company: json!({"employees":[{"id":EMPLOYEE,"sessionId":SESSION,"sessionGeneration":5,"desiredRunning":true,"runtimeRecipe":{"mode":mode},"dockerBinding":{
                "version":1,"operationId":OPERATION,"credentialId":CREDENTIAL,"sessionId":SESSION,"sessionGeneration":5,"containerId":CONTAINER,"imageId":image,
                "originalDigest":digest(&destination.to_string()).unwrap(),"policyDigest":digest(&policy.to_string()).unwrap()
            }}],"dockerEmployeeContinuations":[{"version":3,"employeeId":EMPLOYEE,"credentialId":CREDENTIAL,"phase":"ready","request":{"sessionId":SESSION,"sessionGeneration":5,"operationId":OPERATION},"destination":destination,"policy":policy,
                "planReplacement":{"runtimeNamespace":"session-v1"},"sourceDigest":""}]}),
            state: json!({"sessions":{SESSION:{"id":SESSION,"mode":mode,"status":"idle","workingDir":"/work","docker":{"containerName":CONTAINER,"continuation":{
                "employeeId":EMPLOYEE,"operationId":OPERATION,"sessionGeneration":5,"planReplacement":{"runtimeNamespace":"session-v1"}
            }}}}}),
        };
        fixture.seal_source(provider);
        fixture
    }

    fn seal_source(&mut self, provider: StockProvider) {
        let directory = CompanyWorkers::parse(&self.company.to_string()).unwrap();
        let subject = directory
            .subject(
                EMPLOYEE,
                |_| {
                    Some(SourceHolds {
                        recovery_available: true,
                        stop_pending: false,
                    })
                },
                |_| {
                    Some(SourceObservation {
                        saved: self.state["sessions"][SESSION].to_string(),
                        protocol: provider.protocol(),
                    })
                },
            )
            .unwrap();
        self.company["dockerEmployeeContinuations"][0]["providerSourceDigest"] =
            json!(subject.provider_source_digest);
    }

    fn write(&self) {
        self.file("company.json", &self.company.to_string());
        self.file("state.json", &self.state.to_string());
    }

    fn file(&self, name: &str, wire: &str) {
        let path = self.root.join(name);
        fs::write(&path, wire).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn candidate(&self) -> Option<Candidate> {
        self.write();
        candidate(&self.root, &self.binding).unwrap()
    }
}

#[test]
fn preview_selects_the_same_stock_source_when_stopped_or_on_vacation() {
    use reverie_contracts::{plan_move_status::PreviewInput, subscription_profiles_v1::Provider};
    let mut fixture = Fixture::new();
    fixture.company["employees"][0]["name"] = json!("Casey");
    fixture.company["employees"][0]["desiredRunning"] = json!(false);
    fixture.company["employees"][0]["onVacation"] = json!(true);
    let record = &mut fixture.company["dockerEmployeeContinuations"][0];
    record["destination"]["deployment"] = json!("synthetic");
    let image = record["destination"]["imageId"].clone();
    record["workerImage"] = json!({"imageId":image,"clientManifestDigest":"f".repeat(64)});
    let original = digest(&record["destination"].to_string()).unwrap();
    fixture.company["employees"][0]["dockerBinding"]["originalDigest"] = json!(original);
    let session = &mut fixture.state["sessions"][SESSION];
    session["status"] = json!("stopped");
    session["codexConfig"] = json!({"model":"fixture-model"});
    session["subscriptionProfile"] = json!({"id":"selected-plan"});
    fixture.seal_source(StockProvider::Codex);
    fixture.write();
    let input = PreviewInput {
        employee_id: EMPLOYEE.into(),
        session_id: SESSION.into(),
        to_account: None,
    };
    let preview = plan_preview_source(&fixture.root, &input).unwrap().unwrap();
    assert!(preview.worker.worker.binding() == &fixture.binding);
    assert_eq!(preview.name, r#""Casey""#);
    assert_eq!(preview.model.as_deref(), Some(r#""fixture-model""#));
    assert!(preview.provider == Provider::Openai);
    assert_eq!(
        preview.selection.profile_id.unwrap().units(),
        "selected-plan".encode_utf16().collect::<Vec<_>>()
    );
    assert!(
        scheduled_candidate(&fixture.root, SESSION)
            .unwrap()
            .is_none()
    );

    fixture.company["dockerEmployeeContinuations"][0]["phase"] = json!("provider-issued");
    fixture.write();
    let promoted = plan_preview_source(&fixture.root, &input).unwrap().unwrap();
    assert!(preview.worker.original != promoted.worker.original);

    fixture.state["sessions"][SESSION]["docker"]["continuation"]["sessionGeneration"] = json!(6);
    fixture.write();
    assert!(
        plan_preview_source(&fixture.root, &input)
            .unwrap()
            .is_none()
    );
}

#[test]
fn retained_laptop_candidates_require_one_exact_current_publication() {
    let mut fixture = Fixture::new();
    let record = &mut fixture.company["dockerEmployeeContinuations"][0];
    let image = record["destination"]["imageId"].clone();
    record["workerImage"] = json!({"imageId":image,"clientManifestDigest":"f".repeat(64)});
    fixture.write();
    assert_eq!(
        serde_json::to_value(published_laptop_images(&fixture.root).unwrap()).unwrap(),
        json!([{"imageId":image,"clientManifestDigest":"f".repeat(64)}])
    );
    let rows = fixture.company["dockerEmployeeContinuations"]
        .as_array_mut()
        .unwrap();
    rows.push(rows[0].clone());
    fixture.write();
    assert!(published_laptop_images(&fixture.root).unwrap().is_empty());
    fixture.company["dockerEmployeeContinuations"]
        .as_array_mut()
        .unwrap()
        .pop();
    fixture.company["dockerEmployeeContinuations"][0]["workerImage"]["imageId"] =
        json!(format!("sha256:{}", "a".repeat(64)));
    fixture.write();
    assert!(published_laptop_images(&fixture.root).unwrap().is_empty());
}

#[test]
fn goal_candidates_recheck_company_policy_and_employee_availability() {
    let mut f = Fixture::for_provider("claude", StockProvider::Claude);
    f.write();
    assert_eq!(goal_sessions(&f.root).unwrap(), [SESSION]);
    assert!(goal_candidate(&f.root, SESSION).unwrap().is_some());
    f.company["settings"] = json!([{"assignmentGoals":false}]);
    f.write();
    assert!(goal_sessions(&f.root).unwrap().is_empty());
    assert!(goal_candidate(&f.root, SESSION).unwrap().is_none());
    assert!(scheduled_candidate(&f.root, SESSION).unwrap().is_some());
    f.company["settings"] = json!([]);
    f.company["employees"][0]["onVacation"] = json!(true);
    f.write();
    assert!(goal_sessions(&f.root).unwrap().is_empty());
    assert!(goal_candidate(&f.root, SESSION).unwrap().is_none());
    let codex = Fixture::new();
    codex.write();
    assert!(goal_candidate(&codex.root, SESSION).unwrap().is_none());
}

#[test]
fn initiating_recovery_requires_the_effective_primary_owner_ask_policy() {
    let mut fixture = Fixture::for_provider("claude", StockProvider::Claude);
    let session = ProfileSessionId::parse(SESSION).unwrap();
    for (settings, allowed) in [
        (json!([]), false),
        (json!([{ "crossAccountResume": "ask" }]), true),
        (
            json!([{ "crossAccountResume": "copy", "crossAccountResumeByEmployee": { EMPLOYEE: "ask" } }]),
            true,
        ),
        (
            json!([{ "crossAccountResume": "ask", "crossAccountResumeByEmployee": { EMPLOYEE: "copy" } }]),
            false,
        ),
        (
            json!([{ "crossAccountResume": "ask", "supervisorAutoRepair": false }]),
            false,
        ),
        (
            json!([{ "crossAccountResume": "ask", "supervisorEnabled": false }]),
            false,
        ),
        (
            json!([{ "owner": "workspace", "crossAccountResume": "ask" }]),
            false,
        ),
        (json!([{ "crossAccountResume": "ask" }, {}]), false),
    ] {
        fixture.company["settings"] = settings;
        fixture.write();
        assert_eq!(
            fresh_recovery_candidate(&fixture.root, &session)
                .unwrap()
                .is_some(),
            allowed
        );
        assert!(
            recovery_candidate(&fixture.root, &session)
                .unwrap()
                .is_some()
        );
    }
    fixture.company["settings"] = json!([{ "crossAccountResume": "ask" }]);
    fixture.state["sessions"][SESSION]["status"] = json!("busy");
    fixture.write();
    assert!(
        fresh_recovery_candidate(&fixture.root, &session)
            .unwrap()
            .is_none()
    );
    assert!(
        recovery_candidate(&fixture.root, &session)
            .unwrap()
            .is_some()
    );
}

#[test]
fn recovery_renders_the_selected_saved_recipe_without_resuming_the_old_conversation() {
    let mut fixture = Fixture::for_provider("claude", StockProvider::Claude);
    fixture.company["settings"] = json!([{ "crossAccountResume": "ask" }]);
    let saved = fixture.state["sessions"][SESSION].as_object_mut().unwrap();
    for (key, value) in [
        ("claudeMode", json!("allowedTools")),
        ("allowedTools", json!("Read,Edit")),
        ("model", json!("sonnet")),
        ("effort", json!("ultracode")),
        ("advisorModel", json!("opus")),
        ("claudeSessionChain", json!([OPERATION])),
    ] {
        saved.insert(key.into(), value);
    }
    fixture.seal_source(StockProvider::Claude);
    fixture.write();
    let session = ProfileSessionId::parse(SESSION).unwrap();
    assert_eq!(
        fresh_recovery_sessions(&fixture.root).unwrap(),
        std::slice::from_ref(&session)
    );
    let selected = fresh_recovery_candidate(&fixture.root, &session)
        .unwrap()
        .unwrap();
    let recipe = selected.worker().fresh_launch().unwrap();
    assert_eq!(recipe.original_conversation().as_str(), OPERATION);
    let fresh = NativeOperationId::from_random_bytes([42; 16]);
    let args = recipe.render(&fresh).unwrap().installed_arguments();
    assert_eq!(
        &args[..7],
        [
            "/bin/claude",
            "--allowedTools",
            "Read,Edit",
            "--session-id",
            fresh.as_str(),
            "--model",
            "sonnet"
        ],
    );
    assert_eq!(args[7], "--settings");
    let settings: Json = serde_json::from_str(&args[8]).unwrap();
    assert_eq!(settings["advisorModel"], "opus");
    assert_eq!(settings["ultracode"], true);
    assert_eq!(args.len(), 9);

    fixture.state["sessions"][SESSION]["claudeMode"] = json!("unknown-mode");
    fixture.seal_source(StockProvider::Claude);
    fixture.write();
    assert!(
        fresh_recovery_candidate(&fixture.root, &session)
            .unwrap()
            .is_none()
    );
}

#[test]
fn boxed_recovery_holds_the_native_wake_and_goal_candidates() {
    let fixture = Fixture::for_provider("claude", StockProvider::Claude);
    fixture.write();
    assert!(
        scheduled_candidate(&fixture.root, SESSION)
            .unwrap()
            .is_some()
    );
    assert!(goal_candidate(&fixture.root, SESSION).unwrap().is_some());
    let session = ProfileSessionId::parse(SESSION).unwrap();
    let original = boxed_recovery::OriginalProvider::new(
        NativeOperationId::parse(OPERATION).unwrap(),
        None,
        [1; 32],
    );
    terminal_receipts::InputOwner::acquire(&fixture.root)
        .unwrap()
        .reserve_boxed_recovery(&session, &original, None)
        .unwrap();
    assert!(
        scheduled_candidate(&fixture.root, SESSION)
            .unwrap()
            .is_none()
    );
    assert!(goal_candidate(&fixture.root, SESSION).unwrap().is_none());
}

fn held_claude(fixture: &Fixture, session: &ProfileSessionId) -> boxed_recovery::Attempt {
    let pane = Pane {
        id: "%1".into(),
        pid: 24,
        start_ticks: "42".into(),
        hooks: Hooks::Generation(Generation::parse("old-hook".to_owned()).unwrap()),
    };
    let original = boxed_recovery::OriginalProvider::for_stop(
        NativeOperationId::parse(OPERATION).unwrap(),
        None,
        [1; 32],
        OriginalDecision::new(&pane, DecisionSelection::Copy).unwrap(),
    );
    terminal_receipts::InputOwner::acquire(&fixture.root)
        .unwrap()
        .reserve_boxed_recovery(session, &original, None)
        .unwrap()
}

#[test]
fn only_recovery_can_reselect_the_held_worker_and_its_original_attempt() {
    let mut fixture = Fixture::for_provider("claude", StockProvider::Claude);
    fixture.write();
    let session = ProfileSessionId::parse(SESSION).unwrap();
    let initial = recovery_candidate(&fixture.root, &session)
        .unwrap()
        .unwrap();
    assert!(initial.attempt().is_none());
    let attempt = held_claude(&fixture, &session);
    assert_eq!(
        boxed_recovery::journal_sessions(&fixture.root).unwrap(),
        std::slice::from_ref(&session)
    );
    let recovering = recovery_candidate(&fixture.root, &session)
        .unwrap()
        .unwrap();
    assert_eq!(recovering.attempt(), Some(&attempt));
    assert!(initial.worker() == recovering.worker());
    assert!(!initial.same_recovery(&recovering));
    assert!(
        recovery_candidate(&fixture.root, &session)
            .unwrap()
            .unwrap()
            .same_recovery(&recovering)
    );
    assert!(
        scheduled_candidate(&fixture.root, SESSION)
            .unwrap()
            .is_none()
    );
    assert!(goal_candidate(&fixture.root, SESSION).unwrap().is_none());
    assert!(
        candidate(&fixture.root, &fixture.binding)
            .unwrap()
            .is_none()
    );

    let different = "55555555-5555-4555-8555-555555555555";
    fixture.company["employees"][0]["dockerBinding"]["operationId"] = json!(different);
    fixture.company["dockerEmployeeContinuations"][0]["request"]["operationId"] = json!(different);
    fixture.state["sessions"][SESSION]["docker"]["continuation"]["operationId"] = json!(different);
    fixture.seal_source(StockProvider::Claude);
    fixture.write();
    assert!(
        scheduled(
            &fixture.root,
            SESSION,
            Scheduled::Recovery {
                active: Some(&attempt),
                fresh: false,
            },
        )
        .unwrap()
        .is_some()
    );
    assert!(
        recovery_candidate(&fixture.root, &session)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_boxed_journal_never_displaces_an_owner_stop_or_plan_move() {
    let mut fixture = Fixture::for_provider("claude", StockProvider::Claude);
    fixture.write();
    let session = ProfileSessionId::parse(SESSION).unwrap();
    let attempt = held_claude(&fixture, &session);
    let selected = recovery_candidate(&fixture.root, &session)
        .unwrap()
        .unwrap();
    let move_id = "66666666-6666-4666-8666-666666666666";
    let mut row = json!({"id":move_id,"employeeId":EMPLOYEE,"phase":"waiting"});
    fixture.file("plan-moves.json", &json!([row]).to_string());
    assert!(
        recovery_candidate(&fixture.root, &session)
            .unwrap()
            .is_none()
    );
    row["phase"] = json!("failed");
    fixture.file("plan-moves.json", &json!([row]).to_string());
    assert!(
        recovery_candidate(&fixture.root, &session)
            .unwrap()
            .unwrap()
            .same_recovery(&selected)
    );

    fs::DirBuilder::new()
        .mode(0o700)
        .create(fixture.root.join("owner-stops"))
        .unwrap();
    let stop = format!("owner-stops/{SESSION}.json");
    fixture.file(&stop, "unconfirmed");
    assert!(
        recovery_candidate(&fixture.root, &session)
            .unwrap()
            .is_none()
    );
    fs::remove_file(fixture.root.join(stop)).unwrap();
    fixture.company["employees"][0]["desiredRunning"] = json!(false);
    fixture.write();
    assert!(
        recovery_candidate(&fixture.root, &session)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        boxed_recovery::Journal::new(&fixture.root, &session)
            .inspect()
            .unwrap(),
        Some(attempt)
    );
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn selects_only_the_original_worker_and_session_namespace() {
    let mut f = Fixture::new();
    let selected = f.candidate().unwrap();
    assert!(selected.binding() == &f.binding);
    let probe = selected.probe().unwrap();
    assert_eq!(probe.operation.as_str(), OPERATION);
    assert_eq!(
        probe.namespace.argument(),
        Some("--runtime-namespace=session-v1")
    );
    assert_eq!(probe.hooks.as_str(), HookMode::None.as_str());
    f.binding.session_generation += 1;
    assert!(f.candidate().is_none());
    f.binding.session_generation -= 1;
    f.state["sessions"][SESSION]["docker"]["continuation"]["planReplacement"] = json!({});
    assert!(f.candidate().is_none());
}

#[test]
fn observes_recovery_owner_stop_and_input_holds_without_writes() {
    let mut f = Fixture::new();
    f.company["employeeRecoveryOperations"] =
        json!([{"employeeId":EMPLOYEE,"version":2,"application":{"state":"completed-stopped"}}]);
    assert!(f.candidate().is_some());
    f.company["employeeRecoveryOperations"][0]["application"]["state"] = json!("preparing");
    assert!(f.candidate().is_none());
    f.company["employeeRecoveryOperations"] = json!([]);
    let directory = f.root.join("owner-stops");
    assert!(!directory.exists());
    fs::DirBuilder::new().mode(0o700).create(directory).unwrap();
    f.file(&format!("owner-stops/{SESSION}.json"), "unconfirmed");
    assert!(f.candidate().is_none());
    fs::remove_file(f.root.join(format!("owner-stops/{SESSION}.json"))).unwrap();
    let tag = terminal_receipts::Tag {
        client_id: "a".repeat(32),
        seq: 1,
        fingerprint: "b".repeat(64),
    };
    let terminal_receipts::Admission::Reserved(reservation) =
        terminal_receipts::reserve(&f.root, SESSION, tag, "c".repeat(64)).unwrap()
    else {
        panic!("fixture input did not reserve")
    };
    assert!(f.candidate().is_none());
    terminal_receipts::settle(&f.root, SESSION, &reservation, false).unwrap();
    assert!(f.candidate().is_some());
    f.state["sessions"][SESSION]["terminalInputHeld"] = json!(true);
    assert!(f.candidate().is_none());
}

#[test]
fn saved_ambiguity_exit_and_stock_override_refuse_an_observation() {
    let mut f = Fixture::new();
    f.file(
        "clis.json",
        r#"{"schemaVersion":1,"clis":{"claude":{"label":"Other"},"codex":{}}}"#,
    );
    assert!(f.candidate().is_some());
    f.file(
        "clis.json",
        r#"{"schemaVersion":1,"clis":{"codex":{"capabilities":{"hooks":"always"}}}}"#,
    );
    assert!(f.candidate().is_none());
    fs::remove_file(f.root.join("clis.json")).unwrap();
    f.state["sessions"][SESSION]["paneExit"] = json!({});
    assert!(f.candidate().is_none());
    f.state["sessions"][SESSION]
        .as_object_mut()
        .unwrap()
        .remove("paneExit");
    f.candidate().unwrap();
    let saved = f.state["sessions"][SESSION].to_string();
    f.file(
        "state.json",
        &format!("{{\"sessions\":{{\"{SESSION}\":{saved},\"{SESSION}\":{saved}}}}}"),
    );
    assert!(candidate(&f.root, &f.binding).is_err());
}
