use super::{Command, Kind};
use serde_json::{Value, json};

fn stamp(at: u64, milestones: &[&str]) -> String {
    json!({"id":"i-case","at":at,"by":"member-a","milestones":milestones}).to_string()
}

fn item(command: &Command, current: &str, at: u64) -> Value {
    let wire = command.apply(current, &stamp(at, &["known"])).unwrap();
    serde_json::from_str(&wire).unwrap()
}

#[test]
fn triage_does_not_act_on_a_member_supplied_plan_status() {
    let request = r#"{"title":" New card ","owner":"member-a","status":"done","source":{"roomId":"r","messageId":"m"}}"#;
    let member = Command::parse(Kind::Create, request, false).unwrap();
    let auth = r#"{"bound":true,"edit":true,"manage":false,"member":"member-a","assigned":null}"#;
    assert!(member.authorize(auth).is_ok());
    let card = item(&member, "null", 12);
    assert_eq!(
        card,
        json!({
            "id":"i-case","title":"New card","owner":"member-a","requester":"member-a",
            "source":{"roomId":"r","messageId":"m"},"status":"triage","tags":[],"links":[],"scale":"day",
            "createdAt":12,"updatedAt":12
        })
    );
    let lead = Command::parse(Kind::Create, request, true).unwrap();
    assert_eq!(lead.authorize(auth).unwrap_err().status, 403);
    let created = item(&lead, "null", 12);
    assert_eq!(created["doneAt"], 12);
}

#[test]
fn rechecks_assignee_and_keeps_exact_patch_intent() {
    let before = r#"{"id":"i-case","title":"Retained","status":"done","owner":"member-a","tags":["prior"],"reason":"old","doneAt":7,"createdAt":1,"updatedAt":7}"#;
    let auth =
        r#"{"bound":true,"edit":true,"manage":false,"member":"member-a","assigned":"member-a"}"#;
    let patch = Command::parse(
        Kind::Edit,
        r#"{"status":"doing","reason":"","ifRev":8}"#,
        false,
    )
    .unwrap();
    assert!(patch.authorize(auth).is_ok());
    let reassigned = auth.replace(r#""assigned":"member-a""#, r#""assigned":"member-b""#);
    assert_eq!(patch.authorize(&reassigned).unwrap_err().status, 403);
    let taken = Command::parse(Kind::Edit, r#"{"owner":null}"#, false).unwrap();
    assert_eq!(taken.authorize(auth).unwrap_err().status, 403);
    let audited: Value = serde_json::from_str(&patch.fields()).unwrap();
    assert_eq!(audited, json!({"ifRev":8,"status":"doing","reason":""}));
    let changed = item(&patch, before, 9);
    assert_eq!(changed["owner"], "member-a");
    assert_eq!(changed["reason"], "");
    assert_eq!(changed["tags"], json!(["prior"]));
    assert!(changed.get("doneAt").is_none());
    assert_eq!(changed["updatedAt"], 9);
}

#[test]
fn refuses_incomplete_statuses_and_bad_milestones_and_dates() {
    for (wire, expected) in [
        (
            r#"{"title":"Card","status":"blocked","reason":" "}"#,
            "needs a reason",
        ),
        (
            r#"{"title":"Card","milestoneId":"missing"}"#,
            "No milestone missing",
        ),
        (
            r#"{"title":"Card","start":5,"end":4}"#,
            "end is before start",
        ),
    ] {
        let command = Command::parse(Kind::Create, wire, true).unwrap();
        let error = command.apply("null", &stamp(8, &["known"])).unwrap_err();
        assert_eq!(error.status, 400);
        assert!(error.message.contains(expected));
    }
    assert!(Command::parse(Kind::Edit, r#"{"ifRev":1}"#, false).is_err());
    assert!(
        Command::parse(
            Kind::Edit,
            r#"{"source":{"roomId":"r","messageId":"m"}}"#,
            false
        )
        .is_err()
    );
}
