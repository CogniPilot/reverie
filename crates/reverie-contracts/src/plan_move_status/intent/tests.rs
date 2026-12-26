use super::*;
use serde_json::{Value as Json, json};

const EPOCH: &str = "01000000-0000-4000-8000-000000000000";
const BASE: &str =
    r#""id":"move","employeeId":"expert","sessionId":"source","fromAccount":"a","toAccount":"b""#;

#[test]
fn preserves_javascript_force_and_resource_fingerprints() {
    // Goldens from the previous Node SHA-256 over its JSON.stringify tuple.
    let cases = [
        (
            r#""forceBusy":true,"returnToOffice":true,"handoff":"brief \ud800","targetMode":"codex","sessionGeneration":9007199254740991"#,
            "50f699de69edff508b7ef7a66c97ed8dc84d7b546706297d88b932cfa04a9ae2",
        ),
        (
            concat!(
                r#""forceBusy":false,"handoff":"resource brief","model":"m","purpose":"runtime-refresh","runtimeDigest":"runtime", "#,
                r#""resourceIntent":{"operationId":"op","reservationId":"reservation","profileVersion":"12","profileDigest":"profile","previewDigest":"preview"},"resourceOwnerScope":"scope""#
            ),
            "ef761566a9e2c039d934585d689dffe5b2bbff3e38ccd00ae11b0d29e885aebd",
        ),
        (
            r#""forceBusy":false,"handoff":"old","model":null,"purpose":"runtime-refresh""#,
            "c8f352f84858a5169c75a8cd852f76441163af69fd81257a0cb6b6b148b63331",
        ),
    ];
    for (fields, digest) in cases {
        let intent = MoveIntent::parse(&format!("{{{BASE},{fields}}}")).unwrap();
        assert_eq!(intent.digest(), digest);
        let row = intent.waiting(Some(&[0xd801]), &[0xd802], 25.0).unwrap();
        assert!(intent.matches_record(&row, Some(&[0xd801])));
        assert!(!intent.matches_record(&row, None));
        assert!(!intent.matches_record(
            &row.replace("\"fromAccount\":\"a\"", "\"fromAccount\":\"c\""),
            Some(&[0xd801])
        ));
        assert!(row.contains(r#""name":"\ud802""#));
    }
}

fn fixture(intent: &MoveIntent) -> Json {
    let destination = json!({"containerId":"cid", "imageId":"image"});
    let policy = json!({"cgroup":{"z":true,"a":false}});
    let original = crate::docker_worker_selection::digest(&destination.to_string()).unwrap();
    let policy_digest = crate::docker_worker_selection::digest(&policy.to_string()).unwrap();
    json!({
        "version":1,"purpose":"docker-plan-replacement-seed-v1","moveId":"move",
        "forceBusy":true,"returnToOffice":true,"handoff":"brief","requestDigest":intent.digest(),
        "source": {
            "record": {
                "version":2,"phase":"ready","employeeId":"expert","providerSourceDigest":"recipe",
                "request":{"operationId":"op","sessionId":"source","sessionGeneration":7},
                "credentialId":"cred","destination":destination,"policy":policy
            },
            "binding": {
                "version":1,"operationId":"op","credentialId":"cred","sessionId":"source",
                "sessionGeneration":7,"containerId":"cid","imageId":"image",
                "originalDigest":original,"policyDigest":policy_digest
            },
            "providerSourceDigest":"recipe","observation":{"kind":"stopped"}
        },
        "target": {
            "sessionId":"new","sessionGeneration":8,"operationId":"new-op","credentialId":"new-cred",
            "accountId":"b","accountSnapshotDigest":"snapshot","accountSource":{"kind":"canonical"},
            "workerImage":{"sourceImageId":"image"}
        }
    })
}

#[test]
fn attaches_the_original_source_and_target_and_denies_changed_approval() {
    let move_fields =
        r#""forceBusy":true,"returnToOffice":true,"handoff":"brief","sessionGeneration":7"#;
    let intent = MoveIntent::parse(&format!("{{{BASE},{move_fields}}}")).unwrap();
    let row = intent.waiting(None, &[0xd800], 42.0).unwrap();
    let seed = fixture(&intent);
    assert!(super::super::valid_seed_scope(&seed.to_string()));
    let reservation = intent.reservation(&row, &seed.to_string(), EPOCH).unwrap();
    let reserved = decode(&reservation, MAX_JOURNAL_BYTES as usize).unwrap();
    let cursor = object(reserved.get("dockerReplacement")).unwrap();
    assert_eq!(cursor.get("seed").map(wire), Some(seed.to_string()));
    assert_eq!(reserved.get("newSession"), Some(&text("new")));
    assert_eq!(reserved.get("phase"), Some(&text("waiting")));
    assert_eq!(reserved.get("name"), Some(&Value::String(vec![0xd800])));
    assert!(
        intent
            .reservation(&reservation, &seed.to_string(), EPOCH)
            .is_none()
    );
    for (path, change) in [
        ("/returnToOffice", json!(false)),
        ("/handoff", json!("other request")),
        ("/source/record/employeeId", json!("other expert")),
        ("/source/record/policy/cgroup/a", json!(true)),
        ("/source/providerSourceDigest", json!("another recipe")),
        ("/target/accountId", json!("another plan")),
        ("/target/sessionGeneration", json!(9)),
        ("/target/operationId", json!("op")),
    ] {
        let mut changed = seed.clone();
        *changed.pointer_mut(path).unwrap() = change;
        assert!(
            intent
                .reservation(&row, &changed.to_string(), EPOCH)
                .is_none(),
            "{path}"
        );
    }
}

#[test]
fn native_seed_advances_the_source_generation_and_owns_the_credential_selection() {
    let fields =
        r#""forceBusy":true,"returnToOffice":true,"handoff":"brief","sessionGeneration":7"#;
    let intent = MoveIntent::parse(&format!("{{{BASE},{fields}}}")).unwrap();
    let fixture = fixture(&intent);
    let source = decode(&fixture["source"].to_string(), 16 * 1024).unwrap();
    let mut target = fixture["target"].clone();
    target["sessionGeneration"] = json!(111);
    target["accountSource"] = json!({"kind":"retained-generation"});
    target["runtimeNamespace"] = json!("other");
    let wire = intent
        .seal_seed(&source, &decode(&target.to_string(), 4096).unwrap())
        .unwrap();
    let seed: Json = serde_json::from_str(&wire).unwrap();
    assert_eq!(seed["target"]["sessionGeneration"], 8);
    assert_eq!(seed["target"]["accountSource"], json!({"kind":"canonical"}));
    assert_eq!(seed["target"]["runtimeNamespace"], "session-v1");
    assert_eq!(seed["requestDigest"], intent.digest());
    let row = intent.waiting(None, &[0xd800], 1.0).unwrap();
    assert!(intent.reservation(&row, &wire, EPOCH).is_some());
    target["accountId"] = json!("other");
    assert!(
        intent
            .seal_seed(&source, &decode(&target.to_string(), 4096).unwrap())
            .is_none()
    );
}

fn preparation(intent: &MoveIntent) -> Json {
    let mut source = fixture(intent)["source"].clone();
    let image = format!("sha256:{}", "a".repeat(64));
    source["record"]["owner"] = json!("owner");
    source["record"]["destination"]["imageId"] = json!(image);
    source["binding"]["imageId"] = json!(image);
    source["binding"]["originalDigest"] = json!(
        crate::docker_worker_selection::digest(&source["record"]["destination"].to_string())
            .unwrap()
    );
    source["observation"] = json!({"kind":"stopped", "terminalStateDigest":"b".repeat(64)});
    json!({
        "source": source,
        "recipe": {
            "source": {"id":"source", "mode":"codex", "workingDir":"/workspace",
                "codexConfig":{"model":"old", "resumeSessionId":"native"}},
            "policy": {},
            "registry": {
                "sourceProfile":"openai-account-v1", "targetProfile":"openai-account-v1",
                "sourceThread":"nested-resume-v1", "targetThread":"nested-resume-v1",
                "enabledModes":["claude", "codex"], "envPrefixes":["CODEX_"]
            }
        },
        "target": {
            "sessionId":"02000000-0000-4000-8000-000000000000",
            "operationId":"03000000-0000-4000-8000-000000000000",
            "credentialId":"04000000-0000-4000-8000-000000000000",
            "at":42
        },
        "workerImage": {"imageId":format!("sha256:{}", "c".repeat(64)), "sourceImageId":image,
            "clientManifestDigest":"d".repeat(64)}
    })
}

fn account(id: &str) -> Json {
    let directory = if cfg!(windows) {
        r"C:\synthetic"
    } else {
        "/synthetic"
    };
    json!({"id":id, "provider":"openai", "configDir":directory,
        "realDir":directory, "profileId":id, "profile":{"id":id,"label":"Synthetic","provider":"openai"}})
}

#[test]
fn prepares_the_target_from_the_selected_snapshot_and_shared_stock_recipe() {
    let fields = r#""forceBusy":true,"handoff":"brief","model":"requested","targetMode":"codex","sessionGeneration":7"#;
    let intent = MoveIntent::parse(&format!("{{{BASE},{fields}}}")).unwrap();
    let mut evidence = preparation(&intent);
    evidence["accountSnapshotDigest"] = json!("caller supplied snapshot");
    evidence["recipe"]["account"] = account("other");
    let selected = super::super::AccountSelection::parse(&account("b").to_string()).unwrap();
    let snapshot = "e".repeat(64);
    let seed = intent
        .prepare_seed(intent.digest(), &evidence.to_string(), &selected, &snapshot)
        .unwrap();
    let row = intent
        .waiting(Some(&"owner".encode_utf16().collect::<Vec<_>>()), &[], 42.0)
        .unwrap();
    assert!(intent.reservation(&row, &seed, EPOCH).is_some());
    let seed: Json = serde_json::from_str(&seed).unwrap();
    let mut recipe = evidence["recipe"].clone();
    recipe["operation"] = json!("boxed");
    recipe["input"] = serde_json::from_str(&intent.input_json()).unwrap();
    recipe["account"] = account("b");
    recipe["boxed"] = json!({"sessionId":evidence["target"]["sessionId"], "at":42, "owner":"owner",
        "context":{"kind":"template", "sourceState":"stopped"}});
    let rendered: Json =
        serde_json::from_str(&crate::plan_move_recipe::render(&recipe.to_string()).unwrap())
            .unwrap();
    assert_eq!(seed["target"]["templateDigest"], rendered["templateDigest"]);
    assert_eq!(seed["target"]["model"], "requested");
    assert_eq!(seed["target"]["sessionGeneration"], 8);
    assert_eq!(seed["target"]["accountId"], "b");
    assert_eq!(seed["target"]["accountSnapshotDigest"], snapshot);
    assert_eq!(seed["target"]["provider"], "openai");
}

#[test]
fn rejects_changed_approval_account_image_and_source_proof() {
    let base = BASE.replace(r#""fromAccount":"a""#, r#""fromAccount":"b""#);
    let intent =
        MoveIntent::parse(&format!(r#"{{{base},"forceBusy":true,"handoff":"brief"}}"#)).unwrap();
    let evidence = preparation(&intent);
    let selected = super::super::AccountSelection::parse(&account("b").to_string()).unwrap();
    let other = super::super::AccountSelection::parse(&account("other").to_string()).unwrap();
    let snapshot = "e".repeat(64);
    let prepare =
        |data: &Json| intent.prepare_seed(intent.digest(), &data.to_string(), &selected, &snapshot);
    assert!(prepare(&evidence).is_ok());
    assert!(
        intent
            .prepare_seed("changed", &evidence.to_string(), &selected, &snapshot)
            .is_err()
    );
    assert!(
        intent
            .prepare_seed(intent.digest(), &evidence.to_string(), &other, &snapshot)
            .is_err()
    );
    for (path, changed) in [
        (
            "/workerImage/sourceImageId",
            json!(format!("sha256:{}", "9".repeat(64))),
        ),
        ("/workerImage/imageId", json!("not pinned")),
        (
            "/target/credentialId",
            evidence["target"]["operationId"].clone(),
        ),
        (
            "/recipe/registry/targetProfile",
            json!("anthropic-account-v1"),
        ),
        ("/recipe/registry/targetThread", json!("custom")),
        ("/source/observation/terminalStateDigest", json!("unknown")),
        (
            "/source/observation",
            json!({"kind":"running","init":{"pid":1,"startTicks":"12"},"provider":{"kind":"observed","viewDigest":"1".repeat(64)}}),
        ),
    ] {
        let mut modified = evidence.clone();
        *modified.pointer_mut(path).unwrap() = changed;
        assert!(prepare(&modified).is_err(), "{path}");
    }
}
