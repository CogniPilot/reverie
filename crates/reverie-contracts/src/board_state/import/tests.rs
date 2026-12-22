use super::*;
use jiff::Timestamp;
use serde_json::{Value as Json, json};

fn context() -> Context {
    Context::parse(
        r#"{"timeZone":"America/New_York","roster":[{"id":"e-builder","name":"Builder"}]}"#,
    )
    .unwrap()
}

fn plan(input: Json, at: u64) -> Plan {
    Request::parse(&input.to_string())
        .unwrap()
        .plan(context(), "owner", at, &Authority::owner(true))
        .unwrap()
}

#[test]
fn imports_the_existing_wall_time_policy_at_dst_gaps_and_folds() {
    let calendar = Calendar::new("America/New_York");
    for (local, expected) in [
        ("2026-10-17T14:00", "2026-10-17T18:00:00Z"),
        ("2026-11-02T14:00", "2026-11-02T19:00:00Z"),
        ("2026-03-08T02:30", "2026-03-08T06:30:00Z"),
        ("2026-11-01T01:30", "2026-11-01T05:30:00Z"),
        ("2026-02-31", "2026-03-03T05:00:00Z"),
    ] {
        let stamp = local.encode_utf16().collect::<Vec<_>>();
        let expected = expected.parse::<Timestamp>().unwrap().as_millisecond();
        assert_eq!(calendar.stamp(&stamp).unwrap(), expected, "{local}");
    }
}

#[test]
fn reimport_preserves_legacy_ids_creation_and_closed_decision_fields() {
    let first = plan(
        json!({
            "schedule":{"today":{"date":"2026-10-17","rows":[{"who":" builder ","blocks":[[13,14,"Smoke test","done"]]}]}},
            "content":{"decisions":[{"id":"release","text":"Ship?","options":["Yes","No"]}]}
        }),
        1,
    );
    let result = first.apply(State::empty()).unwrap();
    let mut previous: Json = serde_json::from_str(&result).unwrap();
    previous["decisions"][0]["chosen"] = json!("Yes");
    previous["decisions"][0]["clearedAt"] = json!(2);
    previous["decisions"][0]["clearedBy"] = json!("owner");
    previous["issues"][0]["doneAt"] = json!(2);
    let original = State::parse(&previous.to_string()).unwrap();
    let again = plan(
        json!({
            "schedule":{"today":{"date":"2026-10-17","rows":[{"who":" builder ","blocks":[[13,14,"Smoke test","done"]]}]}},
            "content":{"decisions":[{"id":"release","text":"Shipped","options":["Other","Options"]}]}
        }),
        3,
    );
    let result: Json = serde_json::from_str(&again.apply(original).unwrap()).unwrap();
    assert_eq!(result["issues"].as_array().unwrap().len(), 1);
    assert_eq!(result["issues"][0]["id"], previous["issues"][0]["id"]);
    assert_eq!(result["issues"][0]["owner"], "e-builder");
    assert_eq!(result["issues"][0]["createdAt"], 1);
    assert_eq!(result["issues"][0]["doneAt"], 2);
    assert_eq!(result["decisions"][0]["text"], "Shipped");
    assert_eq!(result["decisions"][0]["options"], json!(["Yes", "No"]));
    assert_eq!(result["decisions"][0]["at"], 1);
    assert_eq!(result["decisions"][0]["clearedBy"], "owner");
}

#[test]
fn imports_ids_using_javascript_utf16_to_utf8_replacement() {
    let plan = Request::parse(
        r#"{"content":{"wins":[{"at":"2026-10-16","who":"Builder","text":"Evidence \ud800"}]}}"#,
    )
    .unwrap()
    .plan(context(), "owner", 3, &Authority::owner(true))
    .unwrap();
    let wire = plan.apply(State::empty()).unwrap();
    assert!(wire.contains(r#"Evidence \ud800"#));
    assert!(wire.contains("w-aeb6774a25"), "{wire}");
}
