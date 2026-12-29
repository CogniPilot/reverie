use super::*;

fn pane() -> PaneObservation {
    PaneObservation {
        pin: ConversationPin::default(),
        session: "codex-a".into(),
        working_dir: "/Somewhere".into(),
        last_submit_at: 100_000.0,
        resume_id: None,
        sibling_submits: vec![108_000.0],
    }
}

#[test]
fn closest_correlation_preserves_the_first_tie_and_drops_a_closer_sibling() {
    let history = concat!(
        "partial first line\n",
        r#"{"session_id":"before","ts":99}"#,
        "\n",
        r#"{"session_id":"after","ts":101}"#,
        "\n",
        r#"{"session_id":"sibling","ts":108}"#,
    );
    assert_eq!(closest(history, &pane()).as_deref(), Some("before"));
    assert!(closest(r#"{"session_id":"sibling","ts":108}"#, &pane()).is_none());
}

#[test]
fn uses_a_turn_context_directory_when_session_metadata_is_incomplete() {
    let header = read_header(concat!(
        "{\n",
        r#"{"type":"session_meta","payload":{"originator":"codex_cli_rs"}}"#,
        "\n",
        r#"{"type":"turn_context","payload":{"cwd":"/Somewhere"}}"#,
        "\n",
        r#"{"type":"turn_context","payload":{"cwd":"/different"}}"#,
    ));
    assert!(header.matches_unclaimed("/somewhere"));
    assert!(!header.matches_unclaimed("/different"));
}

#[test]
fn cwd_fallback_excludes_another_panes_stamp_and_resume_ids_keep_their_shape() {
    let header = read_header(
        r#"{"type":"session_meta","payload":{"cwd":"/Somewhere","originator":"reverie_codex-b"}}"#,
    );
    assert!(!header.matches_unclaimed("/somewhere"));
    assert!(resume_uuid("12345678-0000-7000-8000-000000000001"));
    assert!(!resume_uuid("12345678-0000-7000-A000-000000000001"));
}
