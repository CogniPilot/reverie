//! Project the main subscription windows and banked reset counts from Codex.
use super::{
    Usage,
    quota::{BankedResets, Window},
};
use serde_json::Value;

pub fn read(response: &Value) -> Option<Usage> {
    let limits = &response["rateLimitsByLimitId"]["codex"];
    let limits = if limits.is_null() {
        &response["rateLimits"]
    } else {
        limits
    };
    let mut usage = Usage::default();
    usage.add(&limits["primary"]);
    usage.add(&limits["secondary"]);
    if !usage.has_windows() {
        return None;
    }
    usage.banked_resets = banked_resets(&response["rateLimitResetCredits"]);
    Some(usage)
}

impl Usage {
    fn add(&mut self, raw: &Value) {
        let Some(percent) = raw["usedPercent"].as_f64() else {
            return;
        };
        let window = Window {
            used_percentage: percent.clamp(0.0, 100.0),
            reset_at: milliseconds(&raw["resetsAt"]).unwrap_or_default(),
        };
        match raw["windowDurationMins"].as_f64() {
            Some(300.0) => self.five_hour = Some(window),
            Some(10_080.0) => self.seven_day = Some(window),
            _ => {}
        }
    }
}

fn milliseconds(value: &Value) -> Option<i64> {
    let millis = (value.as_f64()? * 1_000.0).round();
    (millis > 0.0 && millis <= 8_640_000_000_000_000.0).then_some(millis as i64)
}

fn banked_resets(raw: &Value) -> Option<BankedResets> {
    let count = raw.get("availableCount")?;
    let count = count
        .as_f64()
        .or_else(|| count.as_str()?.trim().parse().ok())?;
    if !count.is_finite() || count < 0.0 {
        return None;
    }
    let earliest_expires_at = raw["credits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|credit| credit["status"] == "available")
        .filter_map(|credit| milliseconds(&credit["expiresAt"]))
        .min();
    Some(BankedResets {
        available_count: count.floor(),
        earliest_expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selects_the_main_bucket_and_maps_windows_by_duration() {
        let raw = json!({
            "rateLimits": { "primary": { "usedPercent": 1, "windowDurationMins": 300 } },
            "rateLimitsByLimitId": {
                "codex_bengalfox": { "primary": { "usedPercent": 5, "windowDurationMins": 300 } },
                "codex": {
                    "primary": { "usedPercent": 44, "windowDurationMins": 10080, "resetsAt": 200 },
                    "secondary": { "usedPercent": 17, "windowDurationMins": 300, "resetsAt": 100 }
                }
            }
        });
        let usage = read(&raw).unwrap();
        assert_eq!(usage.five_hour.unwrap().used_percentage, 17.0);
        assert_eq!(usage.seven_day.unwrap().reset_at, 200_000);
    }

    #[test]
    fn validates_windows_and_retains_banked_expiry() {
        let raw = json!({
            "rateLimits": {
                "primary": { "usedPercent": 110, "windowDurationMins": 10080, "resetsAt": 1781409000 },
                "secondary": { "usedPercent": "15", "windowDurationMins": 300 }
            },
            "rateLimitResetCredits": {
                "availableCount": 3, "credits": [
                    { "status": "available", "expiresAt": 1781500000 },
                    { "status": "available", "expiresAt": 1781450000 },
                    { "status": "redeemed", "expiresAt": 1781400000 },
                    { "status": "available", "expiresAt": null }
                ]
            }
        });
        let payload = serde_json::to_value(read(&raw).unwrap()).unwrap();
        assert!(payload.get("fiveHour").is_none());
        assert_eq!(payload["sevenDay"]["usedPercentage"], 100.0);
        assert_eq!(payload["bankedResets"]["availableCount"], 3.0);
        assert_eq!(
            payload["bankedResets"]["earliestExpiresAt"],
            1_781_450_000_000_i64
        );
    }

    #[test]
    fn keeps_a_known_count_without_credit_details_and_omits_unknown_summary() {
        let raw = json!({ "availableCount": 2, "credits": null });
        let resets = banked_resets(&raw).unwrap();
        assert_eq!(resets.available_count, 2.0);
        assert_eq!(resets.earliest_expires_at, None);
        assert!(banked_resets(&json!({"availableCount":"x"})).is_none());
        assert!(
            read(&json!({"rateLimits":{"primary":{"usedPercent":20,"windowDurationMins":60}}}))
                .is_none()
        );
    }
}
