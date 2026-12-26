use super::*;
use reverie_contracts::js_json::parse;

fn saved(wire: &str) -> Object {
    let Value::Object(row) = parse(wire, 8).unwrap() else {
        panic!("expected a saved row");
    };
    row
}

#[test]
fn applies_preparation_and_history_once_in_order() {
    let mut effects = RestoreEffects::new(
        &saved(
            r#"{"pinned":true,"pinnedAt":0,"imageWatcherEnabled":false,"niceValue":-4,"autoResumeEnabled":true,"autoResumeAt":1234,"inputTokens":9,"totalCost":0.25,"color":"blue","flickerFilterEnabled":true}"#,
        ),
        true,
    );
    let mut tab = SessionTab::new(Vec::new(), None);
    let mut runtime = Runtime::new(Vec::new(), false, None);
    let mut usage = SessionUsage::default();
    tab.set_image_watcher(true);
    assert!(effects.complete(&mut tab, &mut usage, 50.0).is_none());
    assert!(!effects.confirm_preparation(&mut tab, &mut runtime));
    let before = effects.take_preparation().unwrap();
    assert!(before.get("nice").is_none());
    assert!(before.get("imageWatcherEnabled").is_none());
    assert_eq!(runtime.priority().nice_value(), 10.0);
    assert!(tab.image_watcher());
    assert!(effects.take_preparation().is_none());
    assert!(effects.complete(&mut tab, &mut usage, 50.0).is_none());
    assert!(effects.confirm_preparation(&mut tab, &mut runtime));
    assert_eq!(runtime.priority().nice_value(), -4.0);
    assert!(!tab.image_watcher());
    assert!(!effects.confirm_preparation(&mut tab, &mut runtime));
    let result = effects.complete(&mut tab, &mut usage, 50.0).unwrap();
    assert_eq!(tab.pinned_at(), Some(0.0));
    assert_eq!(result.automation.resume.unwrap().scheduled_at, Some(1234.0));
    assert!(result.automation.maintenance.is_empty());
    assert_eq!(
        usage.totals(),
        Totals {
            input_tokens: 9.0,
            output_tokens: 0.0,
            total_cost: 0.25
        }
    );
    assert!(result.usage_rejection.is_none());
    assert_eq!(usage.take_daily_delta(), None);
    assert_eq!(tab.color(), "blue");
    assert!(tab.flicker_filter());
    assert!(effects.complete(&mut tab, &mut usage, 50.0).is_none());
}

#[test]
fn a_new_pane_retains_auto_resume_without_a_stale_schedule() {
    let mut effects = RestoreEffects::new(
        &saved(
            r#"{"pinned":true,"autoResumeEnabled":true,"autoResumeAt":1234,"autoCompactThreshold":27}"#,
        ),
        false,
    );
    let mut tab = SessionTab::new(Vec::new(), None);
    let mut runtime = Runtime::new(Vec::new(), false, None);
    let mut usage = SessionUsage::default();
    effects.take_preparation().unwrap();
    assert!(effects.confirm_preparation(&mut tab, &mut runtime));
    usage.observe_transcript(Some(1.0), None);
    let result = effects.complete(&mut tab, &mut usage, 50.0).unwrap();
    assert_eq!(tab.pinned_at(), Some(50.0));
    assert!(result.automation.resume.unwrap().scheduled_at.is_none());
    let [compact] = result.automation.maintenance.as_slice() else {
        panic!("expected one compact setting");
    };
    assert!(compact.mode == Mode::Compact);
    assert!(!compact.enabled);
    assert_eq!(compact.threshold, Some(27.0));
    assert!(result.usage_rejection.is_none());
    assert_eq!(usage.take_daily_delta().unwrap().input_tokens, 1.0);
}
