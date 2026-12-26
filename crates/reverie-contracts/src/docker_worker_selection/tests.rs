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
fn plan_source_requires_the_published_binding_and_its_exact_policy() {
    let (mut employee, mut row) = records();
    row["destination"]["deployment"] = json!("test-office");
    row["workerImage"] = json!({
        "imageId": row["destination"]["imageId"], "clientManifestDigest": "c".repeat(64)
    });
    employee["dockerBinding"]["originalDigest"] =
        json!(digest(&row["destination"].to_string()).unwrap());
    let binding = &employee["dockerBinding"];
    let wire = binding.to_string();
    let source = PlanSource::parse(&row.to_string(), &wire).unwrap();
    assert_eq!(source.scope().container, CONTAINER);
    assert_eq!(source.scope().deployment, "test-office");
    let stamp = source.into_stamp();
    assert!(stamp.matches(
        &row.to_string(),
        &serde_json::to_string_pretty(binding).unwrap()
    ));
    row["phase"] = json!("ready");
    assert!(PlanSource::parse(&row.to_string(), &wire).is_some());
    assert!(!stamp.matches(&row.to_string(), &wire));
    for (field, value) in [
        ("sessionGeneration", json!(6)),
        ("operationId", json!(CREDENTIAL)),
        ("credentialId", json!(OPERATION)),
        ("policyDigest", json!("ab".repeat(32))),
    ] {
        let mut changed = binding.clone();
        changed[field] = value;
        assert!(PlanSource::parse(&row.to_string(), &changed.to_string()).is_none());
    }
    row["policy"]["pool"]["maximum"] = json!(9);
    assert!(PlanSource::parse(&row.to_string(), &wire).is_none());
    row["policy"]["pool"]["maximum"] = json!(8);
    row["phase"] = json!("identity-ready");
    assert!(publication(&employee, &row).is_some());
    assert!(PlanSource::parse(&row.to_string(), &wire).is_none());
}

#[test]
fn init_readback_preserves_positive_decimal_ticks_and_rejects_invalid_output() {
    let ticks = "99999999999999999999";
    assert_eq!(
        plan_source_start_ticks(&format!("{{\"startTicks\":\"{ticks}\"}}\n")).as_deref(),
        Some(ticks)
    );
    for invalid in [
        r#"{"startTicks":""}"#,
        r#"{"startTicks":"0"}"#,
        r#"{"startTicks":"01"}"#,
        r#"{"startTicks":"100000000000000000000"}"#,
        r#"{"startTicks":"123x"}"#,
        r#"{"startTicks":"١٢٣"}"#,
        r#"{"startTicks":"123","startTicks":"456"}"#,
        r#"{"startTicks":"123","other":"ignored"}"#,
        r#"{"startTicks":123}"#,
    ] {
        assert!(plan_source_start_ticks(invalid).is_none());
    }
    assert!(
        plan_source_start_ticks(&format!("{}{{\"startTicks\":\"1\"}}", " ".repeat(4096))).is_none()
    );
}

fn company(employees: &[Value], rows: &[Value]) -> CompanyWorkers {
    CompanyWorkers::parse(
        &json!({
            "employees": employees,
            "dockerEmployeeContinuations": rows,
        })
        .to_string(),
    )
    .unwrap()
}

fn source(id: &str, change: Option<(&str, Value)>) -> Option<SourceObservation> {
    assert_eq!(id, SESSION);
    let mut saved = json!({ "id": SESSION, "mode": "codex", "workingDir": "/work" });
    if let Some((field, value)) = change {
        saved[field] = value;
    }
    Some(SourceObservation {
        saved: saved.to_string(),
        protocol: serde_json::from_value(json!({})).unwrap(),
    })
}

fn clear_holds(id: &str) -> Option<SourceHolds> {
    assert_eq!(id, SESSION);
    Some(SourceHolds {
        recovery_available: true,
        stop_pending: false,
    })
}

#[test]
fn company_selects_the_exact_published_worker_through_all_saved_fingerprint_formats() {
    let (employee, mut row) = records();
    let employees = [employee];
    let observe = |id: &str| source(id, None);
    let subject = company(&employees, &[])
        .subject(EMPLOYEE, clear_holds, observe)
        .unwrap();
    row["sourceDigest"] = json!(subject.source_digest);
    row["providerSourceDigest"] = json!(subject.provider_source_digest);
    for version in [1, 2, 3] {
        row["version"] = json!(version);
        let mut other = row.clone();
        other["employeeId"] = json!("unrelated");
        let directory = company(&employees, &[other, row.clone()]);
        let provider = directory
            .existing_provider(EMPLOYEE, Some(&row.to_string()), clear_holds, observe)
            .unwrap();
        assert_eq!(provider.row_index(), 1);
        assert_eq!(provider.subject().source_digest, subject.source_digest);
        assert_eq!(
            provider.selected_worker().unwrap().binding().credential_id,
            CREDENTIAL
        );
        assert!(
            directory
                .existing_provider(EMPLOYEE, None, clear_holds, |id| {
                    source(id, Some(("workingDir", json!("/different"))))
                })
                .is_none()
        );
    }
}

#[test]
fn stale_or_ambiguous_company_selections_do_not_open_the_saved_session() {
    let (employee, mut row) = records();
    row["version"] = json!(1);
    row["sourceDigest"] = json!("captured");
    let mut other = employee.clone();
    other["id"] = json!("same-session");
    let mut stale = row.clone();
    stale["phase"] = json!("identity-ready");
    for (directory, expected) in [
        (company(&[employee.clone(), other], &[row.clone()]), None),
        (
            company(&[employee.clone(), employee.clone()], &[row.clone()]),
            None,
        ),
        (
            company(std::slice::from_ref(&employee), &[row.clone(), row.clone()]),
            None,
        ),
        (
            company(std::slice::from_ref(&employee), &[row]),
            Some(stale.to_string()),
        ),
    ] {
        assert!(
            directory
                .existing_provider(
                    EMPLOYEE,
                    expected.as_deref(),
                    |_| panic!("unexpected holds read"),
                    |_| panic!("unexpected session read")
                )
                .is_none()
        );
    }
}

#[test]
fn live_holds_and_saved_session_drift_refuse_worker_source_correlation() {
    let (employee, _) = records();
    let directory = company(&[employee], &[]);
    for hold in [
        SourceHolds {
            recovery_available: false,
            stop_pending: false,
        },
        SourceHolds {
            recovery_available: true,
            stop_pending: true,
        },
    ] {
        assert!(
            directory
                .subject(
                    EMPLOYEE,
                    |_| Some(hold),
                    |_| panic!("held work must not read the session")
                )
                .is_none()
        );
    }
    for change in [
        ("id", json!("different-session")),
        ("owner", json!("different-owner")),
        ("remote", json!({})),
        ("terminalInputHeld", json!(true)),
        ("providerDispatchHeld", json!(true)),
        ("docker", json!({"containerName":"retired"})),
    ] {
        assert!(
            directory
                .subject(EMPLOYEE, clear_holds, |id| source(id, Some(change)))
                .is_none()
        );
    }
    assert!(
        directory
            .subject(EMPLOYEE, clear_holds, |id| source(
                id,
                Some(("docker", json!({"containerName": CONTAINER})))
            ))
            .is_some()
    );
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
