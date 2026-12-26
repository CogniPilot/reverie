use super::*;

const INITIAL: &str = r#"{"totalInputTokens":0,"totalOutputTokens":0,"totalCost":0,"totalSessionsCreated":0,"extra":"\ud800"}"#;

fn delta(input_tokens: f64, output_tokens: f64) -> TokenCounts {
    TokenCounts {
        input_tokens,
        output_tokens,
    }
}

#[test]
fn sampling_follows_the_current_live_slot_without_double_counting_or_skipping_valid_readings() {
    use reverie_core::live_sessions::{
        LiveSessions, RegisteredUsage, SessionIdentity, SessionOrigin,
    };
    let source = |id, usage| SessionIdentity::new(vec![id], SessionOrigin::default(), None, usage);
    let mut usage = UsageHistory::read(INITIAL, None).unwrap();
    let mut live = LiveSessions::default();
    let first = RegisteredUsage::default();
    let next = RegisteredUsage::default();
    let invalid = RegisteredUsage::default();
    let slot = live.register(source(1, first.clone()), false).unwrap();
    first.borrow_mut().observe_transcript(Some(2.0), Some(1.0));
    // A repeated registration is still the original tab.
    assert_eq!(live.register(source(1, next.clone()), false), Some(slot));
    assert_eq!(usage.record_live(&live, 1), (true, None));
    assert_eq!(usage.record_live(&live, 2), (false, None));
    first.borrow_mut().observe_transcript(Some(50.0), None);
    assert_eq!(live.register(source(1, next.clone()), true), Some(slot));
    next.borrow_mut().observe_transcript(Some(3.0), Some(4.0));
    for _ in 0..11 {
        invalid
            .borrow_mut()
            .observe_transcript(Some(100_000.0), None);
    }
    live.register(source(2, invalid.clone()), false).unwrap();
    assert_eq!(
        usage.record_live(&live, 3),
        (true, Some(UsageError::InvalidReading))
    );
    assert!(invalid.borrow().daily_delta().is_some());
    assert_eq!(first.borrow().daily_delta(), Some(delta(50.0, 0.0)));
    assert!(
        usage
            .history()
            .unwrap()
            .contains(r#""inputTokens":5,"outputTokens":5"#)
    );
    assert_eq!(live.remove(&[1]), Some(slot));
    next.borrow_mut().observe_transcript(Some(80.0), None);
    assert_eq!(
        usage.record_live(&live, 4),
        (false, Some(UsageError::InvalidReading))
    );
    assert_eq!(next.borrow().daily_delta(), Some(delta(80.0, 0.0)));
}

#[test]
fn retirement_counts_the_whole_session_and_only_the_unrecorded_day_delta() {
    let mut usage = UsageHistory::read(INITIAL, None).unwrap();
    let mut session = SessionUsage::default();
    assert_eq!(
        usage.retire_session(&mut session, &[1], 0),
        (Ok(false), Ok(false))
    );
    assert_eq!(usage.history(), None);
    session.observe_transcript(Some(17.0), Some(3.0));
    session.seed_daily_baseline();
    session.observe_transcript(Some(10.0), Some(5.0));
    assert_eq!(usage.record_session(&mut session, &[1], 0), Ok(true));
    session.observe_transcript(Some(2.0), Some(4.0));
    session.observe_result_cost(2.5);
    assert_eq!(
        usage.retire_session(&mut session, &[1], 1),
        (Ok(true), Ok(true))
    );
    let (totals, _) = usage.aggregate(std::iter::empty()).unwrap();
    assert_eq!(
        totals,
        Totals {
            input_tokens: 29.0,
            output_tokens: 12.0,
            total_cost: 2.5
        }
    );
    assert!(
        usage
            .history()
            .unwrap()
            .contains(r#""inputTokens":12,"outputTokens":9"#)
    );
    assert_eq!(session.daily_delta(), None);
}

#[test]
fn an_invalid_aggregate_preserves_the_other_record_and_reports_the_refusal() {
    let mut session = SessionUsage::default();
    session.observe_transcript(Some(10.0), Some(2.0));
    let mut bad_day = UsageHistory::read(INITIAL, Some("{}")).unwrap();
    assert_eq!(
        bad_day.record_session(&mut session, &[1], 0),
        Err(UsageError::InvalidHistory)
    );
    assert_eq!(
        bad_day.retire_session(&mut session, &[1], 1),
        (Ok(true), Err(UsageError::InvalidHistory))
    );
    assert_eq!(session.daily_delta(), Some(delta(10.0, 2.0)));
    assert_eq!(bad_day.history().as_deref(), Some("{}"));
    let mut bad_global = UsageHistory::read("{}", None).unwrap();
    assert_eq!(
        bad_global.retire_session(&mut session, &[1], 2),
        (Err(UsageError::InvalidHistory), Ok(true))
    );
    assert_eq!(session.daily_delta(), None);
    assert_eq!(bad_global.global(), "{}");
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
