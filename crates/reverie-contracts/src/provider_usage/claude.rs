//! The two Claude subscription limits that Reverie can display.
use super::{Usage, quota::Window};
use jiff::Timestamp;
use serde_json::Value;

pub fn read(response: &Value) -> Option<Usage> {
    let usage = Usage {
        five_hour: window(&response["five_hour"]),
        seven_day: window(&response["seven_day"]),
        ..Usage::default()
    };
    usage.has_windows().then_some(usage)
}

fn window(raw: &Value) -> Option<Window> {
    let percent = raw["utilization"].as_f64()?;
    let reset = raw["resets_at"].as_str()?.parse::<Timestamp>().ok()?;
    let reset_at = reset.as_millisecond();
    (reset_at > 0).then_some(Window {
        used_percentage: percent.clamp(0.0, 100.0),
        reset_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recognizes_empty_and_full_limits_and_ignores_bad_windows() {
        let response = json!({
            "five_hour": { "utilization": 0, "resets_at": "2026-12-17T18:00:00Z" },
            "seven_day": { "utilization": 120, "resets_at": "2026-12-18T07:30:00-05:00" },
            "extra_usage": { "enabled": true }
        });
        let limits = serde_json::to_value(read(&response).unwrap()).unwrap();
        assert_eq!(limits["fiveHour"]["usedPercentage"], 0.0);
        assert_eq!(limits["sevenDay"]["usedPercentage"], 100.0);
        assert_eq!(limits["sevenDay"]["resetAt"], 1_797_597_000_000_i64);
        assert!(limits.get("extraUsage").is_none());
        assert!(read(&json!({"five_hour":{"utilization":6,"resets_at":"invalid"}})).is_none());
        assert!(read(&Value::Null).is_none());
    }
}
