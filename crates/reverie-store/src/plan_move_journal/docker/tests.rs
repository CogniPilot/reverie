use super::*;
use serde_json::{Value as Json, json};

const ORIGINAL: &str = "00000000-0000-4000-8000-000000000001";
const NEXT: &str = "00000000-0000-4000-8000-000000000002";
const SOURCE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TARGET: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const HELPER: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

fn cursor() -> Json {
    json!({"version": 1, "purpose": "docker-plan-replacement-v1", "epoch": ORIGINAL,
        "seed": {"source": {"binding": {"containerId": SOURCE}}}})
}

fn row(cursor: &Json, phase: &str) -> Json {
    json!({"id": "move", "employeeId": "casey", "phase": phase, "dockerReplacement": cursor})
}

fn edit_row(row: &Json, before: &Json, action: &Json) -> Result<Json> {
    let wire = json!([row]).to_string();
    let id: Vec<_> = "move".encode_utf16().collect();
    let updated = Edit::read(&wire, &id, &before.to_string(), &action.to_string())?
        .projection()
        .unwrap();
    Ok(serde_json::from_str::<Vec<Json>>(&updated.wire)
        .unwrap()
        .pop()
        .unwrap())
}

#[test]
fn a_claim_fences_the_original_cursor_and_refuses_an_issued_launch() {
    let original = cursor();
    let claimed = edit_row(
        &row(&original, "waiting"),
        &original,
        &json!({"kind":"claim", "epoch": NEXT}),
    )
    .unwrap();
    assert_eq!(claimed["dockerReplacement"]["epoch"], NEXT);
    assert_eq!(claimed["dockerReplacement"]["seed"], original["seed"]);
    assert_eq!(
        edit_row(&claimed, &original, &json!({"kind":"claim", "epoch": NEXT})),
        Err(CURSOR_CHANGED)
    );

    let mut issued = original;
    issued["paidDispatch"] = json!({"phase": "issued"});
    assert_eq!(
        edit_row(
            &row(&issued, "starting"),
            &issued,
            &json!({"kind":"claim", "epoch": NEXT})
        ),
        Err("Issued Docker provider dispatch cannot be resumed")
    );
}

#[test]
fn publication_records_source_proof_and_preserves_terminal_history() {
    let original = cursor();
    let mut closed = original.clone();
    closed["sourceStop"] = json!({"phase": "closed", "sourceInit": {"pid": 22, "startTicks": "1"}});
    let published = edit_row(
        &row(&original, "stopping"),
        &original,
        &json!({"kind":"publish", "next": closed}),
    )
    .unwrap();
    assert_eq!(published["sourceStopRequested"], true);
    assert_eq!(published["sourceCleanupVerified"], true);
    assert!(
        edit_row(
            &published,
            &closed,
            &json!({"kind":"publish", "next": original})
        )
        .is_err()
    );
    assert!(
        edit_row(
            &published,
            &closed,
            &json!({"kind":"phase", "status":{"phase":"failed"}})
        )
        .is_err()
    );
    assert!(
        edit_row(
            &published,
            &closed,
            &json!({"kind":"phase", "status":{"phase":"completed"}})
        )
        .is_err()
    );
    assert_eq!(
        edit_row(
            &row(&closed, "failed"),
            &closed,
            &json!({"kind":"claim", "epoch": NEXT})
        ),
        Err("Terminal native plan history is immutable")
    );
}

#[test]
fn recovered_move_history_keeps_only_owned_resources_and_requires_a_fresh_source_identity() {
    let mut closed = cursor();
    closed["sourceStop"] = json!({"phase":"closed", "sourceInit":{"pid":22,"startTicks":"1"}});
    let same = json!({"kind":"restore", "init":{"pid":22,"startTicks":"1"}});
    let different = json!({"kind":"restore", "init":{"pid":22,"startTicks":"2"}});
    assert!(edit_row(&row(&closed, "recovery-required"), &closed, &same).is_err());
    let restored = edit_row(&row(&closed, "recovery-required"), &closed, &different).unwrap();
    assert_eq!(restored["restoredSource"]["startTicks"], "2");

    closed["work"] = json!({"destination":{"containerId":TARGET}, "tasks":[
        {"role":"anchor", "containerId":SOURCE},
        {"role":"leaf-helper", "containerId":HELPER},
        {"role":"identity-helper"}
    ]});
    assert!(edit_row(&row(&closed, "recovery-required"), &closed, &different).is_err());
    let result = edit_row(
        &row(&closed, "recovery-required"),
        &closed,
        &json!({"kind":"abandon-owner", "at":33}),
    )
    .unwrap();
    assert_eq!(result["phase"], "failed");
    assert_eq!(result["dockerReplacement"], closed);
    assert_eq!(
        result["dockerAbandonment"]["containers"],
        json!({
            "source": SOURCE, "target": TARGET, "helpers": [{"role":"leaf-helper", "containerId":HELPER}]
        })
    );
}

#[test]
fn preserves_the_exact_utf16_error_and_rejects_duplicate_cursor_data() {
    let state = cursor();
    let wire = json!([row(&state, "waiting")]).to_string();
    let command = r#"{"kind":"phase","status":{"phase":"recovery-required","error":"\ud800","errorCode":"DOCKER_WAIT_INTERRUPTED"}}"#;
    let id: Vec<_> = "move".encode_utf16().collect();
    let edited = Edit::read(&wire, &id, &state.to_string(), command)
        .unwrap()
        .projection()
        .unwrap();
    assert!(edited.wire.contains(r#""error":"\ud800""#));
    let duplicate = format!(r#"{{"epoch":"{ORIGINAL}","epoch":"{NEXT}","seed":{{}}}}"#);
    assert!(Edit::read(&wire, &id, &duplicate, command).is_err());
}
