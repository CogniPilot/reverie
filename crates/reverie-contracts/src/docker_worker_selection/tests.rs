use super::*;
use serde_json::{Value, json};

const EMPLOYEE: &str = "11111111-1111-4111-8111-111111111111";
const SESSION: &str = "22222222-2222-4222-8222-222222222222";
const OPERATION: &str = "33333333-3333-4333-8333-333333333333";
const CREDENTIAL: &str = "44444444-4444-4444-8444-444444444444";
const CONTAINER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn records() -> (Value, Value) {
    let image = format!("sha256:{}", "b".repeat(64));
    let destination = json!({"imageId": image, "containerId": CONTAINER});
    let policy = json!({"pool": {"minimum": 1, "maximum": 8}});
    let employee = json!({
        "id": EMPLOYEE, "sessionId": SESSION, "sessionGeneration": 5, "desiredRunning": true,
        "dockerBinding": {
            "version": 1, "operationId": OPERATION, "credentialId": CREDENTIAL,
            "sessionId": SESSION, "sessionGeneration": 5,
            "containerId": CONTAINER, "imageId": image,
            "originalDigest": digest(&destination.to_string()).unwrap(),
            "policyDigest": digest(&policy.to_string()).unwrap()
        }
    });
    let row = json!({
        "employeeId": EMPLOYEE, "owner": null, "credentialId": CREDENTIAL, "phase": "provider-issued",
        "request": {"sessionId": SESSION, "sessionGeneration": 5, "operationId": OPERATION},
        "destination": destination, "policy": policy
    });
    (employee, row)
}

fn publication(employee: &Value, row: &Value) -> Option<Publication> {
    Publication::correlate(&employee.to_string(), &row.to_string())
}

#[test]
fn continuation_canonicalization_uses_index_then_utf16_order_everywhere() {
    let wire = r#"{"z":[{"\ue000":2.0,"𐀀":"\ud800","b":1e-7,"02":null,"10":10,"2":-0}],"1":true,"__proto__":false}"#;
    let expected = r#"{"1":true,"__proto__":false,"z":[{"2":0,"10":10,"02":null,"b":1e-7,"𐀀":"\ud800","":2}]}"#;
    assert_eq!(
        digest(wire).unwrap(),
        crate::digest::hex(&Sha256::digest(expected.as_bytes()).into())
    );
}

#[test]
fn refuses_rebound_employee_operation_container_or_resource_policy() {
    let (employee, row) = records();
    let worker = publication(&employee, &row)
        .unwrap()
        .selected_worker()
        .unwrap();
    assert_eq!(worker.binding().session_id, SESSION);
    for (pointer, replacement) in [
        ("/employeeId", json!(CREDENTIAL)),
        ("/owner", json!("other-owner")),
        ("/request/operationId", json!(CREDENTIAL)),
        ("/request/sessionGeneration", json!(4)),
        ("/credentialId", json!(SESSION)),
        ("/destination/containerId", json!("b".repeat(64))),
        (
            "/destination/imageId",
            json!(format!("sha256:{}", "a".repeat(64))),
        ),
        ("/policy/pool/maximum", json!(7)),
    ] {
        let mut changed = row.clone();
        *changed
            .pointer_mut(pointer)
            .unwrap_or_else(|| panic!("{pointer}")) = replacement;
        assert!(publication(&employee, &changed).is_none(), "{pointer}");
    }
}

#[test]
fn a_publication_can_remain_accounted_for_when_worker_selection_is_refused() {
    let (mut employee, mut row) = records();
    row["phase"] = json!("identity-ready");
    let held = publication(&employee, &row).unwrap();
    assert!(!held.provider_ready());
    assert!(held.selected_worker().is_none());
    row["phase"] = json!("ready");
    for (field, value) in [
        ("onVacation", json!(true)),
        ("desiredRunning", json!(false)),
        ("bindingMigration", json!({})),
    ] {
        let prior = std::mem::replace(&mut employee[field], value);
        assert!(
            publication(&employee, &row)
                .unwrap()
                .selected_worker()
                .is_none()
        );
        employee[field] = prior;
    }
    employee["owner"] = json!("workspace");
    row["owner"] = json!("workspace");
    assert!(
        publication(&employee, &row)
            .unwrap()
            .selected_worker()
            .is_none()
    );
}

#[test]
fn requires_the_current_owned_terminal_or_original_preparing_attempt() {
    let (employee, row) = records();
    let worker = publication(&employee, &row)
        .unwrap()
        .selected_worker()
        .unwrap();
    let mut terminal = Terminal {
        session_id: SESSION,
        owner_present: false,
        container_id: Some(CONTAINER),
        operation_id: Some(OPERATION),
        dispatch_held: false,
        continuation_current: false,
        input_held: false,
        pane_exited: false,
        original_preparing: false,
        has_process: false,
        stopped: false,
    };
    assert!(!worker.live(&terminal));
    terminal.original_preparing = true;
    assert!(worker.live(&terminal));
    terminal.original_preparing = false;
    terminal.has_process = true;
    terminal.dispatch_held = true;
    assert!(!worker.live(&terminal));
    terminal.continuation_current = true;
    assert!(worker.live(&terminal));
    terminal.input_held = true;
    assert!(!worker.live(&terminal));
    terminal.input_held = false;
    terminal.pane_exited = true;
    assert!(!worker.live(&terminal));
    terminal.pane_exited = false;
    terminal.operation_id = Some(CREDENTIAL);
    assert!(!worker.live(&terminal));
}
