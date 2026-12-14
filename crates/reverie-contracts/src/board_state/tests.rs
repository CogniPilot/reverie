use super::{Draft, State};
use serde_json::{Value, json};

fn board() -> Value {
    json!({
        "version": 1, "rev": 5, "issues": [],
        "milestones": [], "wins": [], "blockers": [], "decisions": [],
        "agents": {}, "marks": [], "plans": {}
    })
}

#[test]
fn reads_legacy_defaults_and_keeps_the_exact_audited_draft() {
    let mut stored = board();
    stored["issues"] = json!([{
        "id": "case", "title": " Issue ", "status": "todo",
        "createdAt": 10, "updatedAt": 11,
        "links": [{"url": " https://example.com/issue "}],
        "track": {"heads":[{"sha":"0123abc", "by":" Reviewer ", "at":20, "gates":[]}], "reviews":[], "applied":[]}
    }]);
    stored["decisions"] = json!([{"id":"prior", "text":" Make a choice? ", "at":2}]);
    stored["agents"] = json!({"member": {"updatedAt": 2, "updatedBy": "member"}});
    let wire = stored.to_string();
    let original = Draft::parse(wire.clone()).unwrap();
    assert_eq!(original.rev(), 5);
    assert_eq!(original.as_str(), wire);
    let view: Value = serde_json::from_str(&State::parse(&wire).unwrap().into_json()).unwrap();
    assert_eq!(
        view["decisions"][0],
        json!({"id":"prior","text":"Make a choice?","where":"","at":2})
    );
    let issue = &view["issues"][0];
    assert_eq!(issue["title"], "Issue");
    assert_eq!(
        issue["links"],
        json!([{"url":"https://example.com/issue","kind":"other"}])
    );
    assert_eq!(issue["scale"], "day");
    assert_eq!(issue["tags"], json!([]));
    assert_eq!(issue["track"]["heads"][0]["by"], "Reviewer");
    assert_eq!(issue["track"]["heads"][0]["ci"], json!([]));
    assert_eq!(view["agents"]["member"]["focus"], "");
    assert_eq!(view["pollNotes"], json!({}));
}

#[test]
fn reports_the_nested_field_before_any_publication() {
    let mut stored = board();
    stored["pollNotes"] =
        json!({"room:poll":{"summary":" update ","updatedAt": 5,"updatedBy":"member"}});
    let view = State::parse(&stored.to_string()).unwrap().into_json();
    assert!(view.contains(r#""summary":"update""#));
    stored["pollNotes"]["room:poll"]["updatedAt"] = json!("yesterday");
    let invalid = State::parse(&stored.to_string()).err().unwrap();
    assert_eq!(invalid.path(), "pollNotes.room:poll.updatedAt");
    assert!(!invalid.capacity());
    stored["wins"] = json!(vec![Value::Null; 501]);
    let full = State::parse(&stored.to_string()).err().unwrap();
    assert_eq!(full.path(), "wins");
    assert!(full.capacity());
}

#[test]
fn retains_legacy_utf16_and_rejects_links_with_nonweb_schemes() {
    let mut stored = board();
    stored["wins"] = json!([{"id":"item", "at":0, "who":"a", "text":"sentinel"}]);
    let wire = stored.to_string().replace("sentinel", r#"\ud800"#);
    assert!(
        State::parse(&wire)
            .unwrap()
            .into_json()
            .contains(r#"\ud800"#)
    );
    stored["issues"] = json!([{
        "id":"item","title":"test","status":"todo","createdAt":0,"updatedAt":0,
        "links":[{"url":"javascript:run()"}],
    }]);
    let invalid = State::parse(&stored.to_string()).err().unwrap();
    assert_eq!(invalid.path(), "issues.0.links.0.url");
}
