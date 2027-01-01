use super::*;

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn conversation() -> ConversationOwner {
    conversation_with_threads(Vec::new())
}

fn conversation_with_threads(threads: Vec<(Vec<u16>, SavedThread)>) -> ConversationOwner {
    ConversationOwner::new(
        LaunchAliases {
            session_id: text("office-session"),
            explicit_resume: None,
            omp_resume: None,
            codex_resume: None,
            configured_resume: None,
        },
        vec![text("original-thread")],
        false,
        threads,
    )
}

#[test]
fn a_snapshot_retains_the_original_compaction_time() {
    let mut original = conversation();
    original
        .report_prompt_cache(r#"{"warm":false,"recacheTokensIfCold":42}"#, 100.0)
        .unwrap();
    original
        .report_prompt_cache(r#"{"warm":true}"#, 200.0)
        .unwrap();
    let mut captured = original.clone();
    assert!(
        !captured
            .report_prompt_cache(r#"{"warm":true}"#, 300.0)
            .unwrap()
    );
    assert_eq!(
        captured.prompt_cache_json().as_deref(),
        Some(r#"{"warm":true,"compactedAt":200}"#)
    );
    assert!(captured.same_session(&original));
}

#[test]
fn malformed_or_non_report_updates_leave_the_previous_cache_intact() {
    let mut owner = conversation();
    owner
        .restore_prompt_cache(r#"{"warm":true,"compactedAt":123}"#)
        .unwrap();
    let before = owner.prompt_cache_json();
    assert_eq!(
        owner.report_prompt_cache(r#"{"warm":true,"warm":false}"#, 200.0),
        Err(PromptCacheError::InvalidJson)
    );
    assert_eq!(
        owner.report_prompt_cache("null", 200.0),
        Err(PromptCacheError::ExpectedReport)
    );
    assert_eq!(owner.prompt_cache_json(), before);
    owner.restore_prompt_cache("null").unwrap();
    assert_eq!(owner.prompt_cache_json(), None);
}

#[test]
fn only_a_changed_conversation_or_new_selection_clears_the_cache() {
    let mut owner = conversation();
    owner.restore_prompt_cache(r#"{"warm":true}"#).unwrap();
    assert!(!owner.observe(text("original-thread"), true).id_changed);
    assert!(owner.prompt_cache_json().is_some());
    assert!(owner.observe(text("next-thread"), true).id_changed);
    assert_eq!(owner.prompt_cache_json(), None);
    owner.restore_prompt_cache(r#"{"warm":true}"#).unwrap();
    owner.begin_selection();
    assert_eq!(owner.prompt_cache_json(), None);
}

#[test]
fn cloning_preserves_legacy_thread_bytes_without_reinterpreting_them() {
    let legacy = vec![u16::from(b'"'), 0xd800, u16::from(b'"')];
    let owner = conversation_with_threads(vec![(
        text("legacy"),
        SavedThread::LegacyJson(legacy.clone()),
    )]);
    let copied = owner.clone();
    let threads: Vec<_> = copied
        .selected()
        .runtime_threads()
        .map(|(key, value)| (key.to_vec(), value.clone()))
        .collect();
    assert_eq!(
        threads,
        vec![(text("legacy"), SavedThread::LegacyJson(legacy))]
    );
}
