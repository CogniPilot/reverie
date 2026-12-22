use super::*;
use serde_json::{Value, json};

const SOURCE: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const TARGET: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const OPERATION: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const CREDENTIAL: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
const OWNER: &str = "owner-a";

fn binding(session: &str, generation: u64) -> Value {
    json!({
        "version": 1, "sessionId": session, "sessionGeneration": generation,
        "containerId": "1".repeat(64), "imageId": format!("sha256:{}", "2".repeat(64)),
        "operationId": OPERATION, "credentialId": CREDENTIAL,
        "originalDigest": "3".repeat(64), "policyDigest": "4".repeat(64),
    })
}

fn choice() -> Value {
    json!({"moveId": "move-1", "toAccount": "claude", "forceBusy": true, "returnToOffice": true})
}

fn capture(purpose: &str) -> Value {
    json!({
        "scope": {
            "requester": {"kind": "owner"},
            "employeeId": "expert", "owner": OWNER, "sessionId": SOURCE,
            "sessionGeneration": 2, "containerId": "1".repeat(64), "purpose": purpose,
            "choice": choice()
        },
        "sourceBinding": binding(SOURCE, 2),
        "sourceRecipe": "5".repeat(64),
    })
}

fn evidence(purpose: &str) -> RequesterEvidence {
    RequesterEvidence::capture(&capture(purpose).to_string()).unwrap()
}

fn journal() -> Value {
    json!({
        "id": "move-1", "subject": {"employeeId": "expert", "owner": OWNER},
        "oldSession": SOURCE, "newSession": TARGET, "toAccount": "claude",
        "choice": choice(), "sourceBinding": binding(SOURCE, 2),
        "sourceOwner": OWNER, "targetSession": TARGET,
    })
}

#[test]
fn captures_only_a_coherent_current_source_and_preserves_owner_string_units() {
    let mut inconsistent = capture("choice");
    inconsistent["sourceBinding"]["sessionGeneration"] = json!(3);
    assert!(RequesterEvidence::capture(&inconsistent.to_string()).is_none());
    let wire = capture("choice").to_string().replace(OWNER, r"\ud800");
    let evidence = RequesterEvidence::capture(&wire).unwrap();
    assert!(evidence.matches_subject(r#"{"employeeId":"expert","owner":"\ud800"}"#));
    assert!(!evidence.matches_subject(r#"{"employeeId":"expert","owner":"\ud801"}"#));
    assert!(!evidence.matches_subject(r#"{"employeeId":"expert"}"#));
}

#[test]
fn reserves_only_the_exact_new_choice() {
    let mut input = choice();
    input["sessionId"] = json!(SOURCE);
    let requester = evidence("choice");
    assert!(requester.matches_reservation(&input.to_string()));
    assert!(!evidence("original").matches_reservation(&input.to_string()));
    for (field, changed) in [
        ("sessionId", json!(TARGET)),
        ("moveId", json!("move-2")),
        ("toAccount", json!("another")),
        ("forceBusy", json!(false)),
        ("returnToOffice", json!(false)),
    ] {
        let mut forged = input.clone();
        forged[field] = changed;
        assert!(
            !requester.matches_reservation(&forged.to_string()),
            "{field}"
        );
    }
}

#[test]
fn correlates_both_journal_owners_the_complete_source_and_the_captured_choice() {
    let requester = evidence("original");
    let original = journal();
    assert!(requester.matches_journal(&original.to_string()));
    for (pointer, changed) in [
        ("/subject/owner", json!("owner-b")),
        ("/subject/employeeId", json!("another-expert")),
        ("/sourceOwner", json!("owner-b")),
        ("/sourceBinding/policyDigest", json!("9".repeat(64))),
        ("/sourceBinding/containerId", json!("9".repeat(64))),
        ("/oldSession", json!(TARGET)),
        ("/newSession", json!(SOURCE)),
        ("/choice/returnToOffice", json!(null)),
        ("/choice/forceBusy", json!(false)),
    ] {
        let mut forged = original.clone();
        *forged.pointer_mut(pointer).unwrap() = changed;
        assert!(!requester.matches_journal(&forged.to_string()), "{pointer}");
    }
    let mut forged = original;
    forged["toAccount"] = json!("forged");
    forged["choice"]["toAccount"] = json!("forged");
    assert!(!requester.matches_journal(&forged.to_string()));
}

#[test]
fn distinguishes_a_live_source_from_a_different_binding_or_recipe() {
    let requester = evidence("choice");
    let mut current = json!({
        "sessionId": SOURCE, "sessionGeneration": 2,
        "binding": binding(SOURCE, 2), "recipe": "5".repeat(64),
    });
    assert!(requester.matches_source_binding(&current.to_string()));
    current["recipe"] = json!("6".repeat(64));
    assert!(!requester.matches_source_binding(&current.to_string()));
    current["recipe"] = json!("5".repeat(64));
    current["binding"]["policyDigest"] = json!("6".repeat(64));
    assert!(!requester.matches_source_binding(&current.to_string()));
}

#[test]
fn accepts_only_the_next_published_binding_with_exact_destination_policy_and_recipe() {
    let requester = evidence("original");
    let destination =
        json!({"containerId": "1".repeat(64), "imageId": format!("sha256:{}", "2".repeat(64))});
    let policy = json!({"resourceClass": "fixture"});
    let mut published_binding = binding(TARGET, 3);
    published_binding["originalDigest"] = json!(digest(&destination.to_string()).unwrap());
    published_binding["policyDigest"] = json!(digest(&policy.to_string()).unwrap());
    let observed = json!({
        "sessionId": TARGET, "sessionGeneration": 3,
        "binding": published_binding, "recipe": "6".repeat(64),
    });
    let publication = json!({
        "paid": true, "published": true, "destination": destination, "policy": policy,
        "target": {"sessionId": TARGET, "sessionGeneration": 3, "operationId": OPERATION,
            "credentialId": CREDENTIAL, "templateDigest": "6".repeat(64)}
    });
    let accepts = |observed: &Value, published: &Value| {
        requester.matches_published_binding(&observed.to_string(), &published.to_string())
    };
    assert!(accepts(&observed, &publication));
    for (path, changed) in [
        ("/paid", json!(false)),
        ("/published", json!(false)),
        ("/destination/containerId", json!("a".repeat(64))),
        ("/policy/resourceClass", json!("another")),
        ("/target/templateDigest", json!("7".repeat(64))),
    ] {
        let mut forged = publication.clone();
        *forged.pointer_mut(path).unwrap() = changed;
        assert!(!accepts(&observed, &forged), "{path}");
    }
    let mut stale = observed;
    let mut forged = publication;
    stale["sessionGeneration"] = json!(4);
    stale["binding"]["sessionGeneration"] = json!(4);
    forged["target"]["sessionGeneration"] = json!(4);
    assert!(!accepts(&stale, &forged));
}

#[test]
fn return_admission_tracks_attendance_and_only_the_published_transition() {
    let mut captured = capture("choice");
    let away = r#"{"onVacation":true,"desiredRunning":false}"#;
    let present = r#"{"onVacation":false,"desiredRunning":true}"#;
    let requester = RequesterEvidence::capture(&captured.to_string()).unwrap();
    assert_eq!(requester.attendance_refusal(away, false), None);
    assert_eq!(requester.attendance_refusal(present, true), None);
    assert_eq!(
        requester.attendance_refusal(present, false),
        Some("attendance changed")
    );
    assert_eq!(
        requester.attendance_refusal(away, true),
        Some("attendance changed")
    );
    captured["scope"]["requester"] = json!({"kind": "agent", "employeeId": "expert"});
    let requester = RequesterEvidence::capture(&captured.to_string()).unwrap();
    assert_eq!(
        requester.attendance_refusal(away, false),
        Some("an agent asked for a return to the office")
    );
}

#[test]
fn delegate_permissions_depend_on_the_exact_actor_and_original_or_new_choice() {
    let mut captured = capture("choice");
    captured["scope"]["requester"] = json!({"kind": "agent", "employeeId": "delegate"});
    let mut delegate = json!({
        "subject": {"employeeId": "delegate", "owner": OWNER},
        "attendance": {"desiredRunning": true},
        "bindingMigration": false,
        "permissions": {"moveOwnPlan": true, "recoverEmployees": true},
    });
    let requester = RequesterEvidence::capture(&captured.to_string()).unwrap();
    assert_eq!(
        requester.delegate_permission(&delegate.to_string()),
        Some("escalation")
    );
    captured["scope"]["purpose"] = json!("original");
    let requester = RequesterEvidence::capture(&captured.to_string()).unwrap();
    assert_eq!(
        requester.delegate_permission(&delegate.to_string()),
        Some("granted")
    );
    delegate["bindingMigration"] = json!(true);
    assert_eq!(requester.delegate_permission(&delegate.to_string()), None);
    delegate["bindingMigration"] = json!(false);
    delegate["subject"]["owner"] = json!("owner-b");
    assert_eq!(requester.delegate_permission(&delegate.to_string()), None);
}
