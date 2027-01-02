use super::*;

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn runtime() -> RuntimeOwner {
    RuntimeOwner::new(text("claude"), true, None, None)
}

fn legacy(value: Option<&str>) -> InitialOverride {
    InitialOverride {
        key: text("CLAUDE_CODE_EFFORT_LEVEL"),
        value: value.map(text),
    }
}

#[test]
fn explicit_preferences_complete_after_preserving_provider_and_environment_values() {
    let mut owner = runtime();
    let mut environment = SessionEnvironment::default();
    let raw = r#"{"model":"selected/model","future":{"kept":true}}"#;
    let mut seed = owner
        .seed_launch(
            &mut environment,
            InitialLaunchSettings {
                model: Some(text("main-model")),
                claude_mode: Some(text("acceptEdits")),
                allowed_tools: Some(text("Read")),
                providers: vec![InitialProvider {
                    field: text("openCodeConfig"),
                    json: Some(raw.into()),
                }],
                overrides: vec![
                    legacy(Some("low")),
                    InitialOverride {
                        key: text("MODEL_SETTING"),
                        value: Some(text("original")),
                    },
                ],
                effort: Some(text("max")),
                advisor_model: Some(text("sonnet")),
                ..InitialLaunchSettings::default()
            },
        )
        .unwrap();
    assert_eq!(
        owner.launch_text(LaunchText::Model),
        Some(text("main-model"))
    );
    assert_eq!(
        owner.launch_text(LaunchText::ClaudeMode),
        Some(text("acceptEdits"))
    );
    assert_eq!(
        owner.launch_text(LaunchText::AllowedTools),
        Some(text("Read"))
    );
    assert_eq!(owner.launch_text(LaunchText::Effort), Some(text("low")));
    assert_eq!(
        owner.provider_options(&text("openCodeConfig")).as_deref(),
        Some(raw)
    );
    assert!(environment.get(&text("CLAUDE_CODE_EFFORT_LEVEL")).is_none());
    assert_eq!(
        environment.get(&text("MODEL_SETTING")),
        Some(text("original").as_slice())
    );
    assert!(seed.finish(&mut owner));
    assert_eq!(owner.launch_text(LaunchText::Effort), Some(text("max")));
    assert_eq!(
        owner.launch_text(LaunchText::AdvisorModel),
        Some(text("sonnet"))
    );
    assert!(!seed.finish(&mut owner));
}

#[test]
fn supported_legacy_efforts_remain_soft_defaults_when_explicit_preferences_are_invalid() {
    for level in ["low", "medium", "high", "xhigh", "max", "ultracode"] {
        let mut owner = runtime();
        let mut environment = SessionEnvironment::default();
        let mut seed = owner
            .seed_launch(
                &mut environment,
                InitialLaunchSettings {
                    overrides: vec![legacy(Some(level))],
                    effort: Some(text("unsupported")),
                    advisor_model: Some(text("unsupported")),
                    ..InitialLaunchSettings::default()
                },
            )
            .unwrap();
        assert!(seed.finish(&mut owner));
        assert_eq!(owner.launch_text(LaunchText::Effort), Some(text(level)));
        assert!(owner.launch_text(LaunchText::AdvisorModel).is_none());
        assert!(environment.get(&text("CLAUDE_CODE_EFFORT_LEVEL")).is_none());
    }
}

#[test]
fn preference_completion_belongs_only_to_the_original_runtime_and_selection() {
    let mut owner = runtime();
    let mut other = runtime();
    let mut environment = SessionEnvironment::default();
    let mut seed = owner
        .seed_launch(
            &mut environment,
            InitialLaunchSettings {
                effort: Some(text("high")),
                ..InitialLaunchSettings::default()
            },
        )
        .unwrap();
    assert!(!seed.finish(&mut other));
    assert!(seed.finish(&mut owner));
    assert!(other.launch_text(LaunchText::Effort).is_none());
    let mut stale = owner
        .seed_launch(
            &mut environment,
            InitialLaunchSettings {
                effort: Some(text("max")),
                ..InitialLaunchSettings::default()
            },
        )
        .unwrap();
    owner.select(text("codex"), true);
    assert!(!stale.finish(&mut owner));
    assert!(!stale.finish(&mut owner));
    assert_ne!(owner.launch_text(LaunchText::Effort), Some(text("max")));
}

#[test]
fn invalid_initial_values_do_not_partially_replace_existing_state() {
    let mut owner = runtime();
    let mut environment = SessionEnvironment::default();
    owner.set_launch_text(LaunchText::Model, Some(text("before")));
    environment.update(Vec::new(), vec![(text("KEPT"), text("value"))]);
    let invalid = InitialLaunchSettings {
        model: Some(text("after")),
        providers: vec![InitialProvider {
            field: text("piConfig"),
            json: Some("not-json".into()),
        }],
        ..InitialLaunchSettings::default()
    };
    assert!(owner.seed_launch(&mut environment, invalid).is_err());
    let invalid = InitialLaunchSettings {
        model: Some(text("after")),
        overrides: vec![InitialOverride {
            key: text("SETTING"),
            value: None,
        }],
        ..InitialLaunchSettings::default()
    };
    assert!(owner.seed_launch(&mut environment, invalid).is_err());
    assert_eq!(owner.launch_text(LaunchText::Model), Some(text("before")));
    assert!(owner.provider_options(&text("piConfig")).is_none());
    assert_eq!(
        environment.get(&text("KEPT")),
        Some(text("value").as_slice())
    );
}

#[test]
fn empty_or_invalid_legacy_values_preserve_environment_generation_and_utf16_metadata() {
    let mut owner = runtime();
    let mut environment = SessionEnvironment::default();
    let recipe = text("initial");
    let original = environment.capture_launch(recipe.clone());
    let model = vec![0xd800];
    let mut seed = owner
        .seed_launch(
            &mut environment,
            InitialLaunchSettings {
                model: Some(model.clone()),
                overrides: vec![legacy(None)],
                ..InitialLaunchSettings::default()
            },
        )
        .unwrap();
    assert!(seed.finish(&mut owner));
    assert_eq!(owner.launch_text(LaunchText::Model), Some(model));
    assert!(owner.launch_text(LaunchText::Effort).is_none());
    assert!(environment.launch_current(&original, &recipe));
}
