use super::*;

fn wire(handoff: &str, extra: &str) -> String {
    format!(
        r#"{{"id":"move-1","employeeId":"expert_2","sessionId":"session-3","toAccount":"claude"{extra},"handoff":{handoff}}}"#
    )
}

#[test]
fn preserves_utf16_and_absent_fields_across_the_adapter() {
    let request = ForceRequest::parse(Some(&wire(
        r#""\ufeff  Start\r\n\r\twith \ud800\ud83d\ude00\u00a0""#,
        "",
    )))
    .unwrap();
    let Value::Object(input) = js_json::parse(&request.input_json(), 1).unwrap() else {
        panic!("expected a transport object");
    };
    assert!(input.get("sessionGeneration").is_none());
    assert!(input.get("returnToOffice").is_none());
    assert!(request.input_json().contains(r#"Start\r\n\r\twith \ud800"#));
    let mut expected: Vec<u16> = "Start \twith ".encode_utf16().collect();
    expected.extend([0xd800, 0xd83d, 0xde00]);
    assert_eq!(request.plain_handoff(), Some(expected));
}

#[test]
fn measures_trimmed_handoff_length_in_javascript_code_units() {
    let exact = serde_json::to_string(&format!("  {}  ", "🙂".repeat(6_000))).unwrap();
    assert!(ForceRequest::parse(Some(&wire(&exact, ""))).is_ok());
    let over = serde_json::to_string(&format!("{}x", "🙂".repeat(6_000))).unwrap();
    assert!(
        ForceRequest::parse(Some(&wire(&over, "")))
            .unwrap_err()
            .contains("<=12000")
    );
    assert!(
        ForceRequest::parse(Some(&wire(r#""\u2028\ufeff""#, "")))
            .unwrap_err()
            .contains(">=1")
    );
}

#[test]
fn rejects_controls_after_shape_parsing_without_treating_tabs_as_controls() {
    for bad in [r#""x\u0000y""#, r#""x\u001by""#, r#""x\u007fy""#] {
        let request = ForceRequest::parse(Some(&wire(bad, ""))).unwrap();
        assert_eq!(request.plain_handoff(), None);
    }
    let request = ForceRequest::parse(Some(&wire(r#""a\tb\nc\r\r\nd""#, ""))).unwrap();
    assert_eq!(
        request.plain_handoff(),
        Some("a\tb c d".encode_utf16().collect())
    );
}

#[test]
fn rejects_authority_fields_and_wrong_shapes() {
    for payload in [
        wire(r#""Ready""#, r#","returnToOffice":false"#),
        wire(r#""Ready""#, r#","fromAccount":"forged""#),
        wire(r#""Ready""#, r#","id":"duplicate""#),
        wire(r#""Ready""#, "").replace("move-1", "illegal.id"),
        wire("42", ""),
        "[]".into(),
        "null".into(),
        "{}".into(),
    ] {
        assert!(ForceRequest::parse(Some(&payload)).is_err(), "{payload}");
    }
    assert!(ForceRequest::parse(None).is_err());
}

#[test]
fn requires_a_positive_safe_integer_when_a_generation_is_supplied() {
    for generation in ["0", "-0", "-1", "1.5", "9007199254740992", "null", r#""1""#] {
        let extra = format!(r#","sessionGeneration":{generation}"#);
        assert!(ForceRequest::parse(Some(&wire(r#""Ready""#, &extra))).is_err());
    }
    for generation in ["1", "1e0", "9007199254740991"] {
        let extra = format!(r#","sessionGeneration":{generation}"#);
        assert!(ForceRequest::parse(Some(&wire(r#""Ready""#, &extra))).is_ok());
    }
}

#[test]
fn restricts_returns_and_rejects_stale_sources_before_dispatch() {
    let forced = ForceRequest::parse(Some(&wire(
        r#""Ready""#,
        r#","returnToOffice":true,"sessionGeneration":8"#,
    )))
    .unwrap();
    assert!(forced.permits_actor(true));
    assert!(!forced.permits_actor(false));
    assert_eq!(
        forced.source_refusal(false, "stale", None),
        Some("Returning with a move requires a boxed employee")
    );
    assert_eq!(
        forced.source_refusal(true, "stale", Some(7.0)),
        Some("The expert changed; refresh before forcing a move")
    );
    for observed in [None, Some(7.0), Some(9.0)] {
        assert_eq!(
            forced.source_refusal(true, "session-3", observed),
            Some("The expert generation changed; refresh before forcing a move")
        );
    }
    assert_eq!(forced.source_refusal(true, "session-3", Some(8.0)), None);
    let compatible =
        ForceRequest::parse(Some(&wire(r#""Ready""#, r#","sessionGeneration":8"#))).unwrap();
    assert!(compatible.permits_actor(false));
    assert_eq!(compatible.source_refusal(false, "session-3", None), None);
}

#[test]
fn prepares_a_move_with_the_validated_source_and_plain_handoff() {
    let forced = ForceRequest::parse(Some(&wire(r#""brief\r\nwith \ud800""#, ""))).unwrap();
    let source = r#"{"backend":"docker","sessionId":"session-3","sessionGeneration":7,"account":"old","model":"selected"}"#;
    let prepared = forced.prepare(source, "claude").unwrap();
    let outgoing = prepared.input_json();
    assert!(outgoing.contains(r#""handoff":"brief with \ud800""#));
    for selection in [
        r#""sessionGeneration":7"#,
        r#""fromAccount":"old""#,
        r#""forceBusy":true"#,
        r#""model":"selected""#,
        r#""targetMode":"claude""#,
    ] {
        assert!(outgoing.contains(selection));
    }
    assert_eq!(
        forced
            .prepare(&source.replace("session-3", "stale"), "claude")
            .err(),
        Some("The expert changed; refresh before forcing a move")
    );
}
