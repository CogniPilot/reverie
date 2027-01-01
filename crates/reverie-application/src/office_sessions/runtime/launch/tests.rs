use super::*;

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

#[test]
fn the_custom_model_changes_only_the_original_respawn_projection() {
    let mut runtime = RuntimeOwner::new(text("pi"), true, None, None);
    let mut environment = SessionEnvironment::default();
    let saved = r#"{"model":"user-model","thinking":"low"}"#;
    runtime
        .set_provider_options(text("piConfig"), Some(saved.to_owned()))
        .unwrap();
    let initial = runtime.provider_launch_options(false, None).unwrap();
    runtime
        .replace_custom_model(
            &mut environment,
            Some(r#"{"endpointId":"local","launchModel":"custom/q"}"#.to_owned()),
            Vec::new(),
        )
        .unwrap();
    let respawn = runtime
        .provider_launch_options(true, Some(&text("piConfig")))
        .unwrap();
    assert_eq!(
        runtime.provider_launch_options(false, None).unwrap(),
        initial
    );
    assert!(respawn.contains(r#""piConfig":{"model":"custom/q","thinking":"low"}"#));
    assert_eq!(
        runtime.provider_options(&text("piConfig")).as_deref(),
        Some(saved)
    );
    runtime
        .replace_custom_model(&mut environment, None, Vec::new())
        .unwrap();
    assert_eq!(
        runtime
            .provider_launch_options(true, Some(&text("piConfig")))
            .unwrap(),
        initial
    );
}

#[test]
fn invalid_custom_model_keeps_the_previous_selection_and_environment() {
    let mut runtime = RuntimeOwner::new(text("claude"), true, None, None);
    let mut environment = SessionEnvironment::default();
    let old = r#"{"endpointId":"original","envKeys":["HOME"],"configDir":"\ud800"}"#;
    let set_home = |value: &str| vec![(text("HOME"), text(value))];
    runtime
        .replace_custom_model(&mut environment, Some(old.to_owned()), set_home("/old"))
        .unwrap();
    let invalid = r#"{"endpointId":"new","envKeys":[false]}"#;
    assert!(
        runtime
            .replace_custom_model(&mut environment, Some(invalid.to_owned()), set_home("/new"))
            .is_err()
    );
    assert_eq!(runtime.custom_model_options().as_deref(), Some(old));
    assert_eq!(
        environment.get(&text("HOME")).map(<[u16]>::to_vec),
        Some(text("/old"))
    );
    let removed = runtime
        .replace_custom_model(&mut environment, None, Vec::new())
        .unwrap()
        .unwrap();
    assert_eq!(removed.config_dir(), Some([0xd800].as_slice()));
    assert_eq!(removed.environment_keys()[0], text("HOME"));
    assert!(environment.get(&text("HOME")).is_none());
}
