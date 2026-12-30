use super::*;

fn id(s: &str) -> Id {
    s.encode_utf16().collect()
}

fn pane(key: &str) -> Registration {
    Registration {
        id: id(key),
        reported: None,
        selected: None,
    }
}

fn profile(name: &str) -> RebootProtocol {
    serde_json::from_value(serde_json::json!({ "profile": name })).unwrap()
}

#[test]
fn protects_live_and_saved_threads_across_store_reentry() {
    let mut store = SessionFragments::default();
    store
        .set(
            id("a"),
            r#"{"id":"a","claudeSessionChain":["old","now"],"resumeSessionId":"previous"}"#.into(),
        )
        .unwrap();
    store
        .set(
            id("b"),
            r#"{"id":"b","mode":"claude","resumeSessionId":"resumed"}"#.into(),
        )
        .unwrap();
    store
        .set(
            id("unregistered"),
            r#"{"id":"unregistered","resumeSessionId":"inactive"}"#.into(),
        )
        .unwrap();
    let mut first = pane("a");
    first.reported = Some(id("provider"));
    first.selected = Some(id("selected"));
    let snapshot = PaneSnapshot::capture(&store, vec![first, pane("b"), pane("new-pane")]);
    let mut calls = 0;
    let live = snapshot
        .observe(|mode| {
            calls += 1;
            assert_eq!(mode, id("claude"));
            store.remove(&id("b"));
            Ok::<_, ()>(profile("conversation-chain-v1"))
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert!(live.conflicts(&id("new-pane"), &[]));
    for name in ["provider", "selected", "now", "resumed"] {
        assert!(live.conflicts(&id("other"), &id(name)));
    }
    for name in ["old", "previous", "inactive"] {
        assert!(!live.conflicts(&id("other"), &id(name)));
    }
}

#[test]
fn uses_only_the_active_codec_even_if_restarting_is_disabled() {
    let mut store = SessionFragments::default();
    store.set(id("cli"), r#"{"id":"cli","mode":"nested","codexConfig":{"resumeSessionId":"rollout"},"resumeSessionId":"stale","openCodeConfig":{"continueSession":"dormant"}}"#.into()).unwrap();
    store.set(id("fork"), r#"{"id":"fork","mode":"other","openCodeConfig":{"continueSession":"original","forkSession":true}}"#.into()).unwrap();
    let snapshot = PaneSnapshot::capture(&store, vec![pane("cli"), pane("fork")]);
    let live = snapshot
        .observe(|mode| {
            Ok::<_, ()>(if mode == id("nested") {
                profile("nested-resume-v1")
            } else {
                profile("forkable-continue-v1")
            })
        })
        .unwrap();
    assert!(live.conflicts(&id("other"), &id("rollout")));
    for name in ["original", "stale", "dormant", ""] {
        assert!(!live.conflicts(&id("other"), &id(name)));
    }
}

#[test]
fn incomplete_lookup_or_displaced_record_never_produces_a_partial_view() {
    let mut store = SessionFragments::default();
    store
        .set(id("active"), r#"{"id":"another","mode":"claude"}"#.into())
        .unwrap();
    let snapshot = PaneSnapshot::capture(&store, vec![pane("active")]);
    assert!(matches!(
        snapshot.observe(|_| Err("lookup")),
        Err(ObservationError::Lookup("lookup"))
    ));
    assert!(matches!(
        snapshot.observe(|_| Ok::<_, ()>(profile("conversation-chain-v1"))),
        Err(ObservationError::InvalidRecord)
    ));
}
