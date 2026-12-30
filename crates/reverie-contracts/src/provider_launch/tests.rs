use super::*;

const ROW: &str = r#"{"mode":"x\ud800","sessionId":"__proto__","owner":"\ud800","version":1,"phase":"dispatch-intent","transport":"native-ordinary","attemptId":"12121212-1212-1212-1212-121212121212","configurationDigest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;

fn envelope(row: &str, kind: &str) -> String {
    format!(r#"{{"version":1,"kind":"{kind}","rows":{{"__proto__":{row}}}}}"#)
}

#[test]
fn saved_row_retains_js_property_order_and_unicode() {
    let existing = envelope(ROW, "observed");
    let history = LaunchHistory::from_json(Some(&existing)).unwrap();
    assert!(history.holds(&"__proto__".encode_utf16().collect::<Vec<_>>()));
    assert!(!history.holds(&[]));
    assert_eq!(history.into_json(), existing);
}

#[test]
fn malformed_history_does_not_select_a_partial_set_of_launches() {
    for row in [
        ROW.replace("\"native-ordinary\"", "[\"native-ordinary\"]"),
        ROW.replace("\"__proto__\"", "\"another-session\""),
        ROW.replace(
            "12121212-1212-1212-1212-121212121212",
            "00000000-0000-0000-0000-000000000000",
        ),
        ROW.replace("\"version\":1", "\"version\":1,\"extra\":false"),
    ] {
        assert!(LaunchHistory::from_json(Some(&envelope(&row, "observed"))).is_err());
    }
    assert!(LaunchHistory::from_json(Some("null")).is_err());
    assert!(
        LaunchHistory::from_json(Some(&envelope(ROW, "unconfirmed")))
            .unwrap()
            .holds(&[])
    );
    assert!(!LaunchHistory::from_json(None).unwrap().holds(&[]));
}

#[test]
fn saved_observation_retains_conflicts_and_loads_nonconflicting_rows() {
    let original = envelope(ROW, "observed");
    let mut history = LaunchHistory::from_json(Some(&original)).unwrap();
    let id: Vec<u16> = "__proto__".encode_utf16().collect();
    let other_id: Vec<u16> = "another".encode_utf16().collect();
    let conflict = ROW.replace("native-ordinary", "local-mux");
    let other = ROW.replace("__proto__", "another");
    let backup = original.replace(ROW, &format!(r#"{conflict},"another":{other}"#));

    assert_eq!(
        history.observe_saved(Some(&original), false),
        vec![(id.clone(), ROW.to_owned())]
    );
    assert!(history.observed());
    assert_eq!(
        history.observe_saved(Some(&backup), true),
        vec![(other_id.clone(), other)]
    );
    assert!(!history.observed());
    assert_eq!(history.row_json(&id).as_deref(), Some(ROW));
    assert!(history.contains(&other_id));
    history.remove_row(&id);
    assert!(!history.contains(&id));
    assert!(history.holds(&id));
}

#[test]
fn history_keeps_its_original_row_after_invalid_observation_or_write() {
    let id: Vec<u16> = "__proto__".encode_utf16().collect();
    let mut history = LaunchHistory::default();
    history.set_row(id.clone(), ROW).unwrap();
    assert!(history.set_row(id.clone(), "null").is_err());
    assert!(history.observe_saved(Some("null"), false).is_empty());
    assert!(!history.observed());
    assert_eq!(history.row_json(&id).as_deref(), Some(ROW));
    assert_eq!(history.into_json(), envelope(ROW, "unconfirmed"));
}

#[test]
fn publication_keeps_javascript_recipe_bytes_and_saved_intent_fields() {
    let scope = LaunchScope::from_json(
        r#"{"sessionId":"__proto__","owner":"\ud800","mode":"x\ud800","workingDir":"/work","transport":"native-ordinary","brokerSocket":"/tmp/launch.sock"}"#,
    )
    .unwrap();
    let live = session_with_original_fields();
    let captured =
        LaunchScope::for_session(&live, "native-ordinary", Some("/tmp/launch.sock".into()))
            .unwrap();
    assert!(LaunchScope::for_session(&live, "other", None).is_none());
    let recipe = r#"{"kind":"mux","sessionId":"__proto__","owner":"\ud800","mode":"x\ud800","command":"cmd","cwd":"/work","environment":{"FOO":"💡"}}"#;
    assert!(scope.matches_execution(recipe));
    assert!(captured.matches_execution(recipe));
    assert_eq!(captured.native_socket(), scope.native_socket());
    assert!(!scope.matches_execution(&recipe.replace(r#""\ud800""#, "null")));
    assert!(!scope.matches_execution(&recipe.replace("/work", "/elsewhere")));
    let attempt = "12121212-1212-1212-1212-121212121212";
    let row = scope.intent(attempt, &fingerprint(recipe));
    assert_eq!(captured.intent(attempt, &fingerprint(recipe)), row);
    assert_eq!(
        row,
        r#"{"version":1,"phase":"dispatch-intent","attemptId":"12121212-1212-1212-1212-121212121212","sessionId":"__proto__","owner":"\ud800","mode":"x\ud800","transport":"native-ordinary","configurationDigest":"6bd13f9e7dcf75ac0f6fa0fb97379b39755695d9264752386a23614f8caa162f"}"#
    );
    let saved = envelope(&row, "observed");
    assert_eq!(
        LaunchHistory::from_json(Some(&saved)).unwrap().into_json(),
        saved
    );
    assert_eq!(scope.native_socket(), Some("/tmp/launch.sock"));
}

fn session_with_original_fields() -> SessionSubject {
    use reverie_core::live_sessions::{RegisteredUsage, SessionIdentity, SessionOrigin};
    use reverie_core::session_terminal::runtime::Runtime;
    use std::{cell::RefCell, rc::Rc};

    let identity = SessionIdentity::new(
        "__proto__".encode_utf16().collect(),
        SessionOrigin {
            working_dir: Some("/work".encode_utf16().collect()),
            ..SessionOrigin::default()
        },
        Some(vec![0xd800]),
        RegisteredUsage::default(),
    );
    let runtime = Runtime::new(vec![u16::from(b'x'), 0xd800], false, None);
    SessionSubject::new(identity, Rc::new(RefCell::new(runtime)))
}
