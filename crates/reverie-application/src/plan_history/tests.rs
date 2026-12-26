use super::*;
use crate::test_process::fixture_directory;
use reverie_contracts::plan_usage_history_v1::{FILE, Observation};
use serde_json::{Value, json};
use std::fs;

fn sample(at: u64, weekly: u64) -> Input {
    Input::Observed(Refresh {
        at: at.into(),
        observations: vec![Observation::Provider {
            account: "account".into(),
            weekly: weekly.into(),
            reset_at: None,
        }],
        forecasts: Vec::new(),
        move_impact: None,
    })
}

#[tokio::test]
async fn settles_accepted_samples_in_order_even_when_the_first_caller_leaves() {
    let root = fixture_directory("plan-history-queue");
    let office = Service::start(root.clone()).unwrap();
    drop(office.submit(sample(600_000, 17)).unwrap());
    let second = office.submit(sample(1_200_000, 20)).unwrap();
    office.settled().unwrap().await.unwrap();

    let snapshot = second.await.unwrap();
    let saved: History = serde_json::from_slice(&fs::read(root.join(FILE)).unwrap()).unwrap();
    assert_eq!(*snapshot.history, saved);
    assert_eq!(
        saved["account"]
            .iter()
            .map(|row| row.weekly.as_u64())
            .collect::<Vec<_>>(),
        [Some(17), Some(20)]
    );
    assert!(snapshot.error.is_none());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn quota_rows_prefer_provider_then_statusline_then_saved_usage_for_signed_in_claude() {
    let root = fixture_directory("plan-quota-rows");
    let office = Service::start(root.clone()).unwrap();
    let at = 1_800_000_000_000u64;
    let row = |usage: Value, statusline: Value, auth: &str, delta: u64| {
        let wire = json!({
            "at": at + delta,
            "coordinatorIds": ["s1"],
            "includePoints": true,
            "accounts": [{
                "subject": {
                    "id":"claude","label":"Claude","provider":"anthropic","isDefault":true,
                    "sessions":[{"id":"s1","name":"Ava","mode":"claude","status":"running"}]
                },
                "reading":{"status":"unavailable","authState":auth,"updatedAt":at + delta,"usage":usage},
                "statusline":statusline
            }]
        });
        office.rows(wire.to_string()).unwrap()
    };
    let usage = |weekly| json!({"sevenDay":{"usedPercentage":weekly,"resetAt":at + 300_000_000}});
    let statusline = json!({"updatedAt":at + 600_000,"usage":usage(24)});
    let provider = row(usage(25), statusline.clone(), "signed-in", 0);
    let fallback = row(Value::Null, statusline.clone(), "signed-in", 600_000);
    let saved = row(Value::Null, Value::Null, "signed-in", 600_001);
    let signed_out = row(Value::Null, statusline, "signed-out", 600_002);
    for (pending, source, percent) in [
        (provider, json!("provider"), Some(25.0)),
        (fallback, json!("statusline"), Some(24.0)),
        (saved, json!("history"), Some(24.0)),
        (signed_out, Value::Null, None),
    ] {
        let view = serde_json::to_value(pending.await.unwrap().unwrap()).unwrap();
        let account = &view["accounts"][0];
        assert_eq!(account["usageSource"], source);
        assert_eq!(account["pace"]["weekly"].as_f64(), percent);
        assert_eq!(account["orchestrator"], true);
        assert!(view["points"]["claude"].is_array());
    }
    office.settled().unwrap().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}
