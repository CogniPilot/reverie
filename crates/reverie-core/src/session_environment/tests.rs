use super::*;

fn text(input: &str) -> Vec<u16> {
    input.encode_utf16().collect()
}

fn entry(key: &str, value: &str) -> EnvEntry {
    (text(key), text(value))
}

fn pending(env: &SessionEnvironment) -> Vec<String> {
    env.removals().map(String::from_utf16_lossy).collect()
}

#[test]
fn changing_and_restoring_environment_cannot_revive_an_old_launch() {
    let mut env = SessionEnvironment::default();
    let recipe = text("recipe");
    env.update(Vec::new(), vec![entry("LAUNCH_ONLY", "initial")]);
    let launch = env.capture_launch(recipe.clone());
    env.update(Vec::new(), vec![entry("LAUNCH_ONLY", "initial")]);
    assert!(env.launch_current(&launch, &recipe));

    let original = env.capture_rollback();
    env.update(Vec::new(), vec![entry("LAUNCH_ONLY", "changed")]);
    assert!(env.restore(&original));
    assert_eq!(
        env.get(&text("LAUNCH_ONLY")),
        Some(text("initial").as_slice())
    );
    assert!(!env.launch_current(&launch, &recipe));
    assert!(env.launch_current(&env.capture_launch(recipe.clone()), &recipe));
}

#[test]
fn a_recipe_change_revokes_only_its_own_check() {
    let env = SessionEnvironment::default();
    let recipe = text("original");
    let launch = env.capture_launch(recipe.clone());
    let independent = env.capture_launch(recipe.clone());
    assert!(!env.launch_current(&launch, &text("changed")));
    assert!(!env.launch_current(&launch, &recipe));
    assert!(env.launch_current(&independent, &recipe));
    assert!(!SessionEnvironment::default().launch_current(&independent, &recipe));
}

#[test]
fn acknowledging_applied_removals_keeps_the_launch_recipe_current() {
    let mut env = SessionEnvironment::default();
    let recipe = text("recipe");
    env.update(vec![text("OLD")], Vec::new());
    let check = env.capture_launch(recipe.clone());
    let applied = env.capture_removals();
    env.acknowledge_removals(&applied);
    assert!(env.launch_current(&check, &recipe));
    env.update(vec![text("OLD")], Vec::new());
    assert!(!env.launch_current(&check, &recipe));
}

#[test]
fn an_old_respawn_only_acknowledges_the_removals_it_received() {
    let mut env = SessionEnvironment::default();
    env.update(vec![text("FIRST"), text("SECOND")], Vec::new());
    let first_launch = env.capture_removals();
    env.update(Vec::new(), vec![entry("FIRST", "restored")]);
    env.update(vec![text("FIRST"), text("THIRD")], Vec::new());
    env.acknowledge_removals(&first_launch);
    assert_eq!(pending(&env), ["FIRST", "THIRD"]);
    env.acknowledge_removals(&env.capture_removals());
    assert!(pending(&env).is_empty());
}

#[test]
fn rollback_preserves_empty_values_and_retires_only_the_attempted_environment() {
    let mut env = SessionEnvironment::default();
    env.update(
        vec![text("PENDING")],
        vec![entry("CODEX_HOME", ""), entry("KEEP", "original")],
    );
    let backup = env.capture_rollback();
    env.select_account(vec![
        entry("CODEX_HOME", "new"),
        entry("LAUNCH_ONLY", "secret"),
    ]);
    let attempted = env.capture_removals();
    assert!(env.restore(&backup));
    assert!(!env.restore(&backup));
    env.acknowledge_removals(&attempted);
    assert_eq!(env.get(&text("CODEX_HOME")), Some([].as_slice()));
    assert_eq!(env.get(&text("KEEP")), Some(text("original").as_slice()));
    assert_eq!(env.get(&text("LAUNCH_ONLY")), None);
    assert_eq!(
        pending(&env),
        [
            "PENDING",
            "CLAUDE_CONFIG_DIR",
            "XDG_DATA_HOME",
            "OPENCODE_CONFIG_CONTENT",
            "LAUNCH_ONLY",
        ]
    );
}

#[test]
fn a_superseded_or_foreign_rollback_cannot_change_the_current_environment() {
    let mut env = SessionEnvironment::default();
    let stale = env.capture_rollback();
    let active = env.capture_rollback();
    let foreign = SessionEnvironment::default().capture_rollback();
    env.update(Vec::new(), vec![entry("LAUNCH_ONLY", "new")]);
    assert!(!env.restore(&stale));
    assert!(!env.restore(&foreign));
    assert_eq!(env.get(&text("LAUNCH_ONLY")), Some(text("new").as_slice()));
    assert!(env.restore(&active));
    assert!(env.entries().is_none());
}

#[test]
fn launch_only_updates_preserve_the_disk_projection_and_utf16_units() {
    let mut env = SessionEnvironment::default();
    let mut legacy_key = text("CLAUDE_CODE_");
    legacy_key.push(0xd800);
    env.update(
        Vec::new(),
        vec![
            (legacy_key.clone(), vec![0xdc00]),
            entry("CODEX_HOME", "/account"),
            entry("XDG_DATA_HOME", "/login"),
            entry("OPENCODE_API_KEY", "secret"),
        ],
    );
    let merged = env.merge_launch(
        vec![
            entry("CODEX_HOME", "/other-account"),
            entry("XDG_DATA_HOME", "/other-login"),
            entry("OPENCODE_API_KEY", "new secret"),
            entry("EMPTY", ""),
        ],
        true,
    );
    assert_eq!(merged, [text("OPENCODE_API_KEY")]);
    let persisted: Vec<_> = env.persisted(true).map(|(key, _)| key.to_vec()).collect();
    assert_eq!(
        persisted,
        [
            legacy_key.clone(),
            text("CODEX_HOME"),
            text("XDG_DATA_HOME")
        ]
    );
    assert_eq!(env.get(&legacy_key), Some([0xdc00].as_slice()));
    assert_eq!(env.persisted(false).count(), 2);
}
