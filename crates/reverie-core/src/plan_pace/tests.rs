use super::*;

const START: f64 = 1_792_195_200_000.0;
const RESET: f64 = START + WEEK_MS;

fn sample(at: f64, weekly: f64) -> Sample {
    Sample {
        at,
        weekly,
        reset_at: Some(RESET),
        misattributed: false,
    }
}

fn input(now: f64, used_percent: f64) -> ForecastInput<'static> {
    ForecastInput {
        signed_in: true,
        five_hour: None,
        seven_day: Some(UsageWindow {
            used_percent: Some(used_percent),
            reset_at: Some(RESET),
        }),
        samples: &[],
        banked_expiry: None,
        now,
    }
}

#[test]
fn ranks_admissible_suggestions_by_weekly_pace_before_the_short_window() {
    let now = START + WEEK_MS / 2.0;
    let mut fresh = input(now, 10.0);
    fresh.five_hour = Some(UsageWindow {
        used_percent: Some(70.0),
        reset_at: Some(now + HOUR_MS),
    });
    let slow = input(now, 40.0);
    let fresh_rank = forecast(&fresh).suggestion_priority().unwrap();
    let slow_rank = forecast(&slow).suggestion_priority().unwrap();
    assert_eq!(fresh_rank.compare(slow_rank), Ordering::Less);
    let short_window = forecast(&input(now, 10.0)).suggestion_priority().unwrap();
    assert_eq!(short_window.compare(fresh_rank), Ordering::Less);
    assert!(forecast(&input(now, 100.0)).suggestion_priority().is_none());
    let signed_out = ForecastInput {
        signed_in: false,
        ..fresh
    };
    assert!(forecast(&signed_out).suggestion_priority().is_none());
}

#[test]
fn chart_rates_match_every_prefix_across_gaps_and_imported_disorder() {
    let window = WeeklyWindow::from_reset(Some(RESET));
    let mut history: Vec<_> = (0..400)
        .map(|i| Sample {
            at: START
                + f64::from(i - 5) * (HOUR_MS / 12.0)
                + if i >= 200 { 8.0 * HOUR_MS } else { 0.0 },
            weekly: f64::from(i % 120) / 4.0,
            misattributed: i % 13 == 0,
            reset_at: Some(if i % 11 == 0 { RESET + WEEK_MS } else { RESET }),
        })
        .collect();
    history.retain(|sample| sample.at >= START && !sample.misattributed);
    let duplicate = history[history.len() - 1];
    let imported = history[100];
    let ordered = history.clone();
    history.extend([duplicate, imported]);
    for readings in [ordered, history] {
        let points = history_points(&readings, window);
        assert_eq!(points.len(), readings.len());
        for (i, point) in points.iter().enumerate() {
            assert_eq!(point.rate, burn_rate(&readings[..=i], point.at, window));
        }
    }
}

#[test]
fn forecasts_only_after_enough_time_to_establish_an_average() {
    let early = forecast(&input(START + 3.0 * HOUR_MS, 9.0));
    assert_eq!(early.burn_basis, None);
    assert_eq!(early.projected, None);
    let after_day = forecast(&input(START + 24.0 * HOUR_MS, 12.0));
    assert_eq!(after_day.elapsed, Some(14.3));
    assert_eq!(after_day.projected, Some(84.0));
    assert_eq!(after_day.runs_out_at, None);
    assert_eq!(after_day.burn_basis, Some(BurnBasis::Average));
    let too_fast = forecast(&input(START + 10.0 * HOUR_MS, 30.0));
    assert_eq!(
        too_fast.runs_out_at,
        Some(START + 10.0 * HOUR_MS + (70.0 / 3.0) * HOUR_MS)
    );
}

#[test]
fn keeps_the_reported_reset_with_an_earlier_credit_cutoff() {
    let now = RESET - 24.0 * HOUR_MS;
    let mut input = input(now, 70.0);
    let readings = [sample(now - 2.0 * HOUR_MS, 66.0), sample(now, 70.0)];
    input.samples = &readings;
    input.banked_expiry = Some(now + 8.0 * HOUR_MS);
    let pace = forecast(&input);
    assert_eq!(pace.window.reset, Some(RESET));
    assert_eq!(pace.budget_stop, input.banked_expiry);
    assert_eq!(pace.burn_basis, Some(BurnBasis::Recent));
    assert_eq!(pace.hours_to_reset, Some(8.0));
    assert_eq!(pace.sustainable_pct_per_hour, Some(3.8));
    assert_eq!(pace.projected, Some(86.0));
    input.banked_expiry = Some(now);
    assert_eq!(forecast(&input).budget_stop, Some(RESET));
}

#[test]
fn uses_the_current_period_and_the_run_after_the_last_discontinuity() {
    let now = START + 40.0 * HOUR_MS;
    let window = WeeklyWindow::from_reset(Some(RESET));
    let readings = [
        sample(now - 3.0 * HOUR_MS, 59.0),
        sample(now - 2.0 * HOUR_MS, 27.0),
        sample(now - HOUR_MS, 61.0),
        Sample {
            reset_at: Some(RESET - WEEK_MS),
            ..sample(now - 5000.0, 2.0)
        },
        Sample {
            misattributed: true,
            ..sample(now - 2000.0, 5.0)
        },
        sample(now, 62.0),
    ];
    assert_eq!(burn_rate(&readings, now, window), Some(1.0));
    assert_eq!(
        burn_rate(
            &[sample(now - 1000.0, 50.0), sample(now, 51.0)],
            now,
            window
        ),
        None
    );
}

#[test]
fn historical_points_keep_prefix_semantics_after_an_out_of_order_import() {
    let now = START + 40.0 * HOUR_MS;
    let window = WeeklyWindow::from_reset(Some(RESET));
    let readings = [
        sample(START - HOUR_MS, 95.0),
        sample(now - 7.0 * HOUR_MS, 8.0),
        sample(now - 5.0 * HOUR_MS, 10.0),
        sample(now - 3.0 * HOUR_MS, 12.0),
        sample(now + HOUR_MS, 14.0),
        sample(now, 13.0),
    ];
    let plotted = history_points(&readings, window);
    assert_eq!(plotted.len(), readings.len() - 1);
    assert_eq!(plotted[4].at, now);
    for (index, point) in plotted.iter().enumerate() {
        assert_eq!(
            point.rate,
            burn_rate(&readings[..=index + 1], point.at, window)
        );
    }
    assert_eq!(history_points(&readings[..5], window), plotted[..4]);
}

#[test]
fn preserves_recommendation_thresholds_and_rounding() {
    assert_eq!(
        recommend(true, None, Some(9.0), Some(-15.1)),
        Recommendation::Push
    );
    assert_eq!(
        recommend(true, None, Some(75.0), Some(15.1)),
        Recommendation::Ease
    );
    assert_eq!(
        recommend(true, None, Some(70.0), Some(15.0)),
        Recommendation::Steady
    );
    assert_eq!(
        recommend(true, Some(95.0), None, None),
        Recommendation::Stop
    );
    assert_eq!(
        recommend(true, None, Some(100.0), None),
        Recommendation::Stop
    );
    assert_eq!(recommend(false, None, None, None), Recommendation::Login);
    assert_eq!(recommend(true, None, None, None), Recommendation::Unknown);
    assert_eq!(round1(-15.25), -15.2);
}
