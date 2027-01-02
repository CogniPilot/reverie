use super::*;
use serde_json::{Value, json};

fn text(value: &str) -> Utf16String {
    value.to_owned().into()
}

fn summary(run: &OfficeRunSummary, now: f64) -> Value {
    serde_json::from_str(&run.summary_json(now).unwrap()).unwrap()
}

#[test]
fn summaries_keep_the_event_wire_format_and_account_for_current_activity() {
    let mut registry = OfficeRunSummaries::new();
    let run = registry.open(text("session"), text("Old"), 0.0, false);
    run.record_start(text("claude"), text("/workspace"), 10.0)
        .unwrap();
    run.record_activity(true, 100.0).unwrap();
    run.record_tokens(48_750.0, 1_250.0, 130.0).unwrap();
    run.record_tokens(48_000.0, 1_900.0, 140.0).unwrap();
    run.record_activity(false, 300.0).unwrap();
    run.record_hook(
        text("stop"),
        Some(text("Tool: Bash")),
        r#"{"eventType":"stop"}"#.into(),
        400.0,
    )
    .unwrap();
    run.record_error(text("connection lost"), None, 450.0)
        .unwrap();

    let current = registry.open(text("session"), text("ignored"), 500.0, false);
    current.set_name(text("Renamed")).unwrap();
    let view = summary(&current, 500.0);
    assert_eq!(view["sessionName"], "Renamed");
    assert_eq!(view["startedAt"], 0);
    assert_eq!(view["lastUpdatedAt"], 450);
    assert_eq!(
        view["stats"],
        json!({
            "totalTokensUsed": 49900, "peakTokens": 50000, "totalTimeActiveMs": 200,
            "totalTimeIdleMs": 300, "errorCount": 1, "warningCount": 0,
            "lastIdleAt": 300, "lastWorkingAt": 100,
        })
    );
    let events = view["events"].as_array().unwrap();
    assert_eq!(events.len(), 6);
    assert_eq!(events[2]["details"], "Input: 48.8k, Output: 1.3k");
    assert_eq!(events[4]["metadata"], json!({"eventType": "stop"}));
    assert_eq!(events[4]["severity"], "warning");
    assert!(events[5].get("details").is_none());
}

#[test]
fn the_native_registry_trims_events_and_keeps_replacements_independent() {
    let mut registry = OfficeRunSummaries::new();
    let original = registry.open(text("session"), text("Old"), 0.0, true);
    for i in 1..=1001 {
        original
            .record_error(text("Synthetic error"), None, f64::from(i))
            .unwrap();
    }
    let view = summary(&original, 1002.0);
    let events = view["events"].as_array().unwrap();
    assert_eq!(events.len(), 800);
    assert_eq!(events.first().unwrap()["timestamp"], 202);
    assert_eq!(view["stats"]["errorCount"], 1001);

    let replacement = registry.open(text("session"), text("New"), 1003.0, true);
    original.record_activity(true, 1004.0).unwrap();
    assert_eq!(summary(&replacement, 1005.0)["events"], json!([]));
    assert_eq!(registry.ids().len(), 1);
    registry.finish(text("session"), 1006.0).unwrap();
    assert!(registry.get(text("session")).is_none());
    assert_eq!(
        summary(&replacement, 1006.0)["events"][0]["type"],
        "session_stopped"
    );
}

#[test]
fn summary_text_and_hook_metadata_keep_lone_utf16_units() {
    let mut registry = OfficeRunSummaries::new();
    let tracker = registry.open(text("session"), vec![0xd800].into(), 0.0, false);
    tracker
        .record_hook(text("stop"), None, r#"{"opaque":"\udfff"}"#.into(), 1.0)
        .unwrap();
    let view = tracker.summary_json(2.0).unwrap();
    assert!(view.contains(r#""sessionName":"\ud800""#));
    assert!(view.contains(r#""opaque":"\udfff""#));
}
