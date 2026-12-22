use super::*;
use crate::provider_view::Selection;
use reverie_contracts::office_hook::boxed_claude_settings;

#[test]
fn fresh_start_binds_the_retained_dead_pane_and_empty_start_marker() {
    let attempt = NativeOperationId::from_random_bytes([7; 16]);
    let new_generation = NativeOperationId::from_random_bytes([8; 16]);
    let pane = Pane {
        selection: Selection {
            pane: "%2".into(),
            pid: 21,
            hooks: Generation::parse("original".into()),
        },
        start: 40,
    };
    let retention = Retention::new(&attempt, &pane);
    let old_marker = format!("{}:21:40:22:41:21:34816", attempt.as_str());
    let values = strings(["10", "$1", "@3", "%2", "21", "1", &old_marker, "on", ""])
        .try_into()
        .unwrap();
    let guard = StartGuard::new(values, &pane, &retention).unwrap();
    assert!(guard.condition().contains("#{==:#{pane_dead},1}"));
    assert!(
        guard
            .condition()
            .contains("#{==:#{@reverie-provider-recovery-start},}")
    );
    let mut wrong = guard.0.clone();
    wrong[8] = "prior-start".into();
    assert!(StartGuard::new(wrong, &pane, &retention).is_err());
    let mut wrong = guard.0.clone();
    wrong[4] = "99".into();
    assert!(StartGuard::new(wrong, &pane, &retention).is_err());

    let settings = serde_json::to_string(&boxed_claude_settings()).unwrap();
    let launch = FreshClaudeLaunch::checked(
        strings([
            "claude",
            "--session-id",
            attempt.as_str(),
            "--settings",
            &settings,
        ]),
        &attempt,
    )
    .unwrap();
    let marker = format!("{}:{}", attempt.as_str(), new_generation.as_str());
    let action = start_commands(&guard, &marker, &new_generation, launch).unwrap();
    assert!(action.contains(&format!(
        "\"/bin/claude\" \"--session-id\" \"{}\"",
        attempt.as_str()
    )));
    assert!(action.contains(&format!(
        "REVERIE_HOOK_GENERATION={}",
        new_generation.as_str()
    )));
    assert!(action.find("set-option").unwrap() < action.find("respawn-pane").unwrap());
    assert!(!action.contains("--resume"));
}
