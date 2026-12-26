use super::*;

#[test]
fn interactive_start_only_clears_the_breaker_for_an_explicit_boolean() {
    assert_eq!(
        decode_interactive_start(r#"{"other":{"ignored":[]}}"#),
        Some(false)
    );
    assert_eq!(
        decode_interactive_start(r#"{"clearBreaker":true}"#),
        Some(true)
    );
    assert_eq!(
        decode_interactive_start(r#"{"clearBreaker":false}"#),
        Some(false)
    );
    assert_eq!(decode_interactive_start(r#"{"clearBreaker":"true"}"#), None);
    assert_eq!(decode_interactive_start("[]"), None);
}

#[test]
fn preserves_the_existing_source_variants_and_recovery_options() {
    let input = RuntimeRequest::decode(
        r#"{"mode":"claude","source":{"kind":"subscription","profileId":"plan"},"forceRestart":false,"confirmSessionId":"session","model":"a/b:c.d_[7]-x","effort":""}"#,
    )
    .unwrap();
    assert_eq!(
        input.source,
        Source::Subscription("plan".encode_utf16().collect())
    );
    assert_eq!(input.model, Some("a/b:c.d_[7]-x".encode_utf16().collect()));
    assert_eq!(input.effort, Some(Vec::new()));
    assert_eq!(input.recovery.force_restart, Some(false));
    assert_eq!(
        input.recovery.confirm_session_id,
        Some("session".encode_utf16().collect())
    );
    let local = RuntimeRequest::decode(
        r#"{"mode":"claude","source":{"kind":"local","endpointId":"\ud800"}}"#,
    )
    .unwrap();
    assert_eq!(local.source, Source::Local(vec![0xd800]));
    assert_eq!(local.recovery, Recovery::decode("{}").unwrap());
    assert!(local.model.is_none());
    assert!(local.effort.is_none());
}

#[test]
fn applies_the_existing_utf16_limits_and_strict_object_fields() {
    let recovery = |field: &str| format!(r#"{{"confirmSessionId":"{field}"}}"#);
    assert!(Recovery::decode(&recovery(&"😀".repeat(50))).is_ok());
    assert!(Recovery::decode(&recovery(&"😀".repeat(51))).is_err());
    for body in [
        r#"{"forceRestart":"true"}"#,
        r#"{"confirmSessionId":""}"#,
        r#"{"confirmSessionId":null}"#,
        r#"{"mode":"claude"}"#,
        "[]",
    ] {
        assert!(Recovery::decode(body).is_err(), "{body}");
    }
    for body in [
        r#"{"mode":"claude","source":{"kind":"subscription","profileId":"a","endpointId":"b"}}"#,
        r#"{"mode":"claude","source":{"kind":"local","profileId":"a"}}"#,
        r#"{"mode":"claude","source":{"kind":"local","endpointId":""}}"#,
        r#"{"mode":"claude","source":{"kind":"local","endpointId":"a"},"model":"a b"}"#,
        r#"{"mode":"claude","source":{"kind":"local","endpointId":"a"},"model":null}"#,
        r#"{"mode":"claude","source":{"kind":"local","endpointId":"a"},"unexpected":true}"#,
    ] {
        assert!(RuntimeRequest::decode(body).is_err(), "{body}");
    }
}
