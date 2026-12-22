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
fn publication_keeps_javascript_recipe_bytes_and_saved_intent_fields() {
    let scope = LaunchScope::from_json(
        r#"{"sessionId":"__proto__","owner":"\ud800","mode":"x\ud800","workingDir":"/work","transport":"native-ordinary","brokerSocket":"/tmp/launch.sock"}"#,
    )
    .unwrap();
    let recipe = r#"{"kind":"mux","sessionId":"__proto__","owner":"\ud800","mode":"x\ud800","command":"cmd","cwd":"/work","environment":{"FOO":"💡"}}"#;
    assert!(scope.matches_execution(recipe));
    assert!(!scope.matches_execution(&recipe.replace(r#""\ud800""#, "null")));
    assert!(!scope.matches_execution(&recipe.replace("/work", "/elsewhere")));
    let row = scope.intent("12121212-1212-1212-1212-121212121212", &fingerprint(recipe));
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
