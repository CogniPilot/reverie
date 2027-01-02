use super::*;

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn content_config() -> SessionCreation {
    let mut config = setup();
    config.runtime.mode = text("opencode");
    config.launch.subscription = Some(r#"{"provider":"openai","id":"plan"}"#.into());
    config.launch.config_content_env = true;
    config.launch.content_key = Some(text("OPENCODE_CONFIG_CONTENT"));
    config
}

#[test]
fn subscription_default_requires_both_provider_and_registry_capability() {
    let key = text("OPENCODE_CONFIG_CONTENT");
    let original = content_config().create().unwrap();
    assert_eq!(
        original.environment.get(&key),
        Some(text(r#"{"model":"openai/gpt-5.4"}"#).as_slice())
    );
    let mut no_capability = content_config();
    no_capability.launch.config_content_env = false;
    let mut other = content_config();
    other.launch.subscription = Some(r#"{"provider":"other"}"#.into());
    for config in [no_capability, other] {
        let session = config.create().unwrap();
        assert_eq!(session.environment.get(&key), None);
    }
}

#[test]
fn selected_content_and_explicit_preferences_win_without_rewriting_saved_inputs() {
    use reverie_contracts::terminal_lane_v1::session_graph::{InitialOverride, InitialProvider};
    use reverie_core::session_terminal::runtime::launch::LaunchText;
    let mut config = content_config();
    let key = text("OPENCODE_CONFIG_CONTENT");
    let raw = r#"{"configContent":"{\"kept\":1,\"account\":\"old\"}","autoAllowTools":true,"model":"specific","extra":7}"#;
    config.launch.providers.push(InitialProvider {
        field: text("openCodeConfig"),
        json: Some(raw.into()),
    });
    config.launch.overrides = vec![
        InitialOverride {
            key: key.clone(),
            value: Some(text(r#"{"account":"new","model":"account"}"#)),
        },
        InitialOverride {
            key: text("CLAUDE_CODE_EFFORT_LEVEL"),
            value: Some(text("low")),
        },
    ];
    config.launch.effort = Some(text("high"));
    let session = config.create().unwrap();
    assert_eq!(
        session
            .runtime
            .provider_options(&text("openCodeConfig"))
            .as_deref(),
        Some(raw)
    );
    assert_eq!(
        session.runtime.launch_text(LaunchText::Effort),
        Some(text("high"))
    );
    assert_eq!(
        session.environment.get(&text("CLAUDE_CODE_EFFORT_LEVEL")),
        None
    );
    assert_eq!(
        session.environment.get(&key),
        Some(
            text(r#"{"kept":1,"account":"new","model":"specific","permission":{"*":"allow"}}"#)
                .as_slice()
        )
    );
}

#[test]
fn present_empty_override_suppresses_default_and_bad_config_prevents_construction() {
    use reverie_contracts::terminal_lane_v1::session_graph::InitialOverride;
    let key = text("OPENCODE_CONFIG_CONTENT");
    let mut config = content_config();
    config.launch.overrides.push(InitialOverride {
        key: key.clone(),
        value: Some(vec![]),
    });
    let session = config.create().unwrap();
    assert_eq!(session.environment.get(&key), Some([].as_slice()));
    let mut invalid = content_config();
    invalid.launch.overrides.push(InitialOverride {
        key,
        value: Some(text("[]")),
    });
    assert!(matches!(
        invalid.create(),
        Err(CreationError::InvalidContent)
    ));
}

fn setup() -> SessionCreation {
    SessionCreation {
        launch: InitialLaunchSettings::default(),
        identity: IdentityCreation {
            id: text("original"),
            origin: SessionOrigin {
                parent_session_id: Some(text("original")),
                ..SessionOrigin::default()
            },
            owner: Some(text("owner")),
        },
        runtime: RuntimeCreation {
            mode: text("claude"),
            accepts_prompts: true,
            resume_id: Some(text("resumed")),
            priority: None,
        },
        placement: SessionConfiguration {
            use_mux: true,
            docker: false,
            remote: false,
            worker_socket: None,
            resource_launch: false,
            remote_viewer: false,
            discovered: false,
            docker_continuation: false,
            restored_hold: false,
            restored_unconfirmed_input: false,
        },
        tab: TabCreation {
            name: text("w1-original"),
            source: None,
        },
        conversation: ConversationCreation {
            omp_resume: Some(text("lower-priority-alias")),
            codex_resume: None,
            configured_resume: None,
            chain: Vec::new(),
            pending: false,
            threads: Vec::new(),
        },
    }
}

#[test]
fn controls_follow_the_original_identity_and_runtime_after_creation() {
    let mut parts = setup().create().unwrap();
    assert_eq!(parts.identity.origin().parent_session_id, None);
    assert_eq!(parts.controls.subject.id(), parts.identity.id());
    assert_eq!(
        parts.conversation.selected().id(),
        Some(text("resumed").as_slice())
    );
    let (_, bound_runtime) = parts.controls.subject.reserve_restore();
    assert!(Rc::ptr_eq(&bound_runtime, &parts.runtime.shared()));
    let generation = parts.runtime.generation();
    parts.runtime.select(text("shell"), false);
    parts.identity.set_owner(Some(text("replacement-owner")));
    assert_eq!(parts.controls.subject.mode(), text("shell"));
    assert_eq!(
        parts.controls.subject.owner(),
        Some(text("replacement-owner"))
    );
    assert!(!parts.runtime.generation_current(&generation));
    assert_eq!(parts.tab.borrow().name(), text("w1-original").as_slice());
}

#[test]
fn restoration_and_live_observations_share_only_the_original_graph_counters() {
    let first = setup().create().unwrap();
    let second = setup().create().unwrap();
    let claim = first.identity.reserve_restore();
    first.usage.borrow_mut().observe_transcript(Some(12.), None);
    assert_eq!(
        claim.with_usage(|usage| {
            usage.seed_daily_baseline();
            Some(usage.totals().tokens())
        }),
        Some(12.)
    );
    assert_eq!(first.usage.borrow().daily_delta(), None);
    first.identity.set_owner(None);
    assert!(
        claim
            .with_usage(|usage| {
                usage.clear_tokens();
                Some(())
            })
            .is_none()
    );
    assert_eq!(first.usage.borrow().totals().tokens(), 12.);
    assert_eq!(second.usage.borrow().totals().tokens(), 0.);
}

#[test]
fn separate_session_graphs_never_share_authority_or_accept_conflicting_placement() {
    let mut first = setup().create().unwrap();
    let second = setup().create().unwrap();
    first.identity.set_owner(None);
    first.runtime.select(text("shell"), false);
    assert_eq!(second.controls.subject.owner(), Some(text("owner")));
    assert_eq!(second.controls.subject.mode(), text("claude"));
    assert!(!first.conversation.same_session(&second.conversation));
    let mut invalid = setup();
    invalid.placement.remote = true;
    assert!(matches!(
        invalid.create(),
        Err(CreationError::InconsistentPlacement)
    ));
}
