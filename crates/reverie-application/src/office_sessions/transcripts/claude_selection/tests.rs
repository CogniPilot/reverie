use super::*;

fn observation() -> SubmitObservation {
    SubmitObservation {
        working_dir: "/workspace".encode_utf16().collect(),
        timestamp: 20_000.0,
        sibling_conversations: vec!["original-sibling".into()],
        sibling_timestamps: vec![24_000.0],
    }
}

#[test]
fn prefers_the_later_row_at_equal_distance_and_excludes_foreign_sessions() {
    let history = concat!(
        "incomplete row\n",
        r#"{"project":"/workspace","sessionId":"before","timestamp":19900}"#,
        "\n",
        r#"{"project":"/workspace","sessionId":"after","timestamp":20100}"#,
        "\n",
        r#"{"project":"/workspace","sessionId":"original-sibling","timestamp":20000}"#,
        "\n",
        r#"{"project":"/workspace","sessionId":"sibling-is-closer","timestamp":23800}"#,
        "\n",
        r#"{"project":"/different","sessionId":"different-project","timestamp":20000}"#,
    );
    assert_eq!(closest(history, &observation()).as_deref(), Some("after"));
}

#[test]
fn requires_safe_names_live_submission_evidence_and_the_match_window() {
    let history = concat!(
        r#"{"project":"/workspace","sessionId":"legitimate-but-old","timestamp":9999}"#,
        "\n",
        r#"{"project":"/workspace","sessionId":"","timestamp":20000}"#,
        "\n",
        r#"{"project":"/workspace","sessionId":"missing-timestamp"}"#,
    );
    assert!(closest(history, &observation()).is_none());
    assert!(!valid_name("two components"));
    assert!(!valid_name("a/b"));
    assert!(valid_name("conversation.archive-1"));
}

#[test]
fn leaves_a_match_if_another_panes_submission_is_closer() {
    let history = r#"{"project":"/workspace","sessionId":"closer-to-sibling","timestamp":23800}"#;
    assert!(closest(history, &observation()).is_none());
}

#[test]
fn accepts_the_legacy_recovery_prefix_and_real_uuid_shapes() {
    assert_eq!(restored_prefix("Restored-ABCD1234"), Some("ABCD1234"));
    assert_eq!(restored_prefix("restored-abcd"), None);
    assert!(!uuid_name("12345678-0000-7000-8000-000000000001"));
    assert!(uuid_name("12345678-0000-5000-A000-000000000001"));
}
