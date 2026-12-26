use super::*;

const INITIAL: &str = r#"{"totalInputTokens":0,"totalOutputTokens":0,"totalCost":0,"totalSessionsCreated":0,"extra":"\ud800"}"#;

fn delta(input_tokens: f64, output_tokens: f64) -> TokenCounts {
    TokenCounts {
        input_tokens,
        output_tokens,
    }
}

#[test]
fn utc_days_trim_in_order_without_carrying_contributors_over_midnight() {
    let mut usage = UsageHistory::read(INITIAL, None).unwrap();
    assert_eq!(usage.history(), None);
    let day = 86_400_000;
    for index in 0..31 {
        let now = index * day;
        usage.record(delta(10.0, 4.0), Some(&[10]), now).unwrap();
        usage
            .record(delta(2.0, -2.0), Some(&[10]), now + day - 1)
            .unwrap();
    }
    let Value::Object(stats) = usage.history.unwrap() else {
        panic!()
    };
    let Some(Value::Array(rows)) = stats.get("daily") else {
        panic!()
    };
    assert_eq!(rows.len(), 30);
    assert_eq!(
        wire(&rows[0]),
        r#"{"date":"1970-01-31","inputTokens":12,"outputTokens":2,"estimatedCost":0.00033,"sessions":1}"#
    );
    assert!(wire(&rows[29]).contains("1970-01-02"));
}

#[test]
fn preserves_extension_fields_and_validates_the_whole_update_before_publication() {
    let old = r#"{"extra":true,"daily":[{"date":"1970-01-01","inputTokens":9,"extra":"\ud800","outputTokens":1,"sessions":3}]}"#;
    let mut usage = UsageHistory::read(INITIAL, Some(old)).unwrap();
    assert_eq!(usage.history().as_deref(), Some(old));
    for bad in [f64::NAN, f64::NEG_INFINITY, 1_000_001.0, -1_000_001.0] {
        assert!(usage.record(delta(1.0, bad), Some(&[5]), 100).is_err());
    }
    assert_eq!(usage.history().as_deref(), Some(old));
    usage.record(delta(1.0, 1.0), Some(&[5]), 100).unwrap();
    let updated = usage.history().unwrap();
    assert!(updated.contains(r#""inputTokens":10,"extra":"\ud800","outputTokens":2,"sessions":3"#));
    assert_eq!(usage.global(), INITIAL);
    usage.created(100).unwrap();
    assert!(
        usage
            .global()
            .contains(r#""totalSessionsCreated":1,"extra":"\ud800","lastUpdatedAt":100"#)
    );
}

#[test]
fn malformed_counters_and_overflow_do_not_change_other_fields() {
    let old =
        r#"{"daily":[{"date":"1970-01-01","inputTokens":null,"outputTokens":1,"sessions":3}]}"#;
    let mut usage = UsageHistory::read(INITIAL, Some(old)).unwrap();
    assert!(usage.record(delta(2.0, 1.0), Some(&[5]), 100).is_err());
    assert_eq!(usage.history().as_deref(), Some(old));
    let huge = Totals {
        input_tokens: 1.0,
        output_tokens: 3.0,
        total_cost: f64::MAX,
    };
    usage.retire(huge, 1).unwrap();
    let saved = usage.global();
    assert!(usage.retire(huge, 2).is_err());
    assert_eq!(usage.global(), saved);
    assert!(usage.aggregate([huge].into_iter()).is_err());
}
