use super::*;
use crate::plan_pace::WEEK_MS;

const MINUTE: f64 = 60_000.0;
const NOW: f64 = 1_798_595_000_000.0;
const RESET: f64 = NOW + 3.0 * 24.0 * HOUR_MS;

fn spend(rate: f64, from: f64, through: f64, start: f64) -> Vec<CostSample> {
    (0..=((through - from) / MINUTE) as u32)
        .map(|minute| CostSample {
            at: from + f64::from(minute) * MINUTE,
            cost: start + rate * f64::from(minute) / 60.0,
        })
        .collect()
}

fn samples(rate: f64, from: f64, through: f64, start: f64) -> Vec<Sample> {
    (0..=((through - from) / (5.0 * MINUTE)) as u32)
        .map(|bucket| Sample {
            at: from + f64::from(bucket) * 5.0 * MINUTE,
            weekly: round(start + rate * f64::from(bucket) / 12.0, 0),
            reset_at: Some(RESET),
            misattributed: false,
        })
        .collect()
}

fn input<'a>(usage: &'a [Sample], sessions: &'a [Session<'a>]) -> Input<'a> {
    Input {
        label: "Claude 5x",
        usage,
        sessions,
        window: WeeklyWindow::from_reset(Some(RESET)),
        now: NOW,
    }
}

#[test]
fn rates_the_current_run_and_counts_spend_across_restarts() {
    let mut costs = spend(5.0, NOW - 40.0 * MINUTE, NOW - 20.0 * MINUTE, 30.0);
    costs.extend(spend(5.0, NOW - 19.0 * MINUTE, NOW, 0.5));
    let ordered = Costs::new(&costs);
    assert_eq!(ordered.rate(NOW), Some(5.0));
    assert_eq!(ordered.rate(NOW - 2.0 * HOUR_MS), Some(0.0));
    assert_eq!(ordered.rate(NOW - 15.0 * MINUTE), None);
    assert_eq!(round(ordered.used(NOW - 40.0 * MINUTE, NOW), 3), 3.75);
    costs.reverse();
    assert_eq!(Costs::new(&costs).rate(NOW), Some(5.0));
}

#[test]
fn recognizes_tiers_and_preserves_the_prior_for_an_unnamed_plan() {
    assert_eq!(prior_conversion("Codex 20 x").tier, Some(Tier::Twenty));
    assert_eq!(prior_conversion("Claude Max").tier, Some(Tier::Five));
    assert_eq!(prior_conversion("ChatGPT Plus").tier, Some(Tier::One));
    assert_eq!(prior_conversion("network-proxy v20xs").tier, None);
    assert_eq!(prior_conversion("Unknown").pct_per_usd, 0.2);
    assert_eq!(
        prior_conversion("20x").pct_per_usd,
        prior_conversion("5x").pct_per_usd / 4.0
    );
    // A 20x label takes precedence over Max, including whitespace accepted by the office.
    assert_eq!(
        prior_conversion("MAX: 20\u{feff}x").tier,
        Some(Tier::Twenty)
    );
}

#[test]
fn apportions_realtime_burn_and_reports_fit_with_the_same_conversion() {
    let start = NOW - 6.0 * HOUR_MS;
    let usage = samples(2.0, start, NOW, 20.0);
    let busy = spend(3.0, start, NOW, 0.0);
    let light = spend(1.0, start, NOW, 0.0);
    let idle = spend(2.0, start, NOW - 2.0 * HOUR_MS, 0.0);
    let sessions = [
        Session {
            id: "idle",
            name: "Idle",
            costs: &idle,
        },
        Session {
            id: "busy",
            name: "Busy",
            costs: &busy,
        },
        Session {
            id: "light",
            name: "Light",
            costs: &light,
        },
    ];
    let burn = measure(&input(&usage, &sessions), None);
    assert!(burn.conversion.learned);
    assert_eq!(burn.usd_per_hour, 4.0);
    assert_eq!(burn.agents[0].id, "busy");
    assert_eq!(burn.agents[0].share, Some(0.75));
    assert_eq!(burn.agents[2].usd_per_hour, Some(0.0));
    assert_eq!(burn.fit.unwrap().n, 6);
    assert!(burn.realtime_low <= burn.realtime_per_hour);
    assert!(burn.realtime_high >= burn.realtime_per_hour);
    assert_eq!(measure(&input(&[], &sessions), None).fit, None);
}

#[test]
fn compares_only_readings_in_the_week_and_excludes_marked_samples() {
    let start = NOW - 24.0 * HOUR_MS;
    let clean = samples(1.0, start, NOW, 20.0);
    let spend = spend(2.0, start, NOW, 0.0);
    let sessions = [Session {
        id: "agent",
        name: "Agent",
        costs: &spend,
    }];
    let expected = measure(&input(&clean, &sessions), None);
    let mut mixed = clean.clone();
    let other = clean.iter().map(|sample| Sample {
        reset_at: Some(RESET - WEEK_MS),
        weekly: 90.0,
        ..*sample
    });
    let marked = clean.iter().map(|sample| Sample {
        misattributed: true,
        weekly: 99.0,
        ..*sample
    });
    mixed.extend(other);
    mixed.extend(marked);
    let checked = measure(&input(&mixed, &sessions), None);
    assert_eq!(checked.check, expected.check);
    assert_eq!(checked.conversion, expected.conversion);
    assert_eq!(checked.fit, expected.fit);
}

#[test]
fn requires_enough_rise_to_learn_and_measures_unexplained_usage() {
    let start = NOW - BURN_WINDOW_MS;
    let costs = spend(3.0, start, NOW, 0.0);
    let sessions = [Session {
        id: "agent",
        name: "Agent",
        costs: &costs,
    }];
    let usage = samples(3.0, start, NOW, 20.0);
    let input = input(&usage, &sessions);
    let history = History::new(&input);
    let fit = fit(&history, NOW, 0.5).unwrap();
    assert!(fit.bias_per_hour < -1.0);
    assert!(fit.mae_per_hour > 1.0);
    assert_eq!(fit.n, 6);
    let small_rise = samples(0.1, start, NOW, 20.0);
    let short_input = Input {
        usage: &small_rise,
        ..input
    };
    assert_eq!(
        measure(&short_input, None).conversion,
        prior_conversion(input.label)
    );
}

#[test]
fn backtest_rejects_a_drop_as_an_outcome_and_requires_a_steady_rate() {
    let start = NOW - 24.0 * HOUR_MS;
    let mut usage = samples(1.0, start, NOW, 20.0);
    let costs = spend(2.0, start, NOW, 0.0);
    let sessions = [Session {
        id: "agent",
        name: "Agent",
        costs: &costs,
    }];
    let clean = measure(&input(&usage, &sessions), None)
        .check
        .check
        .unwrap();
    usage
        .iter_mut()
        .find(|sample| sample.at == NOW - 10.0 * HOUR_MS)
        .unwrap()
        .weekly = 0.0;
    let dipped = measure(&input(&usage, &sessions), None)
        .check
        .check
        .unwrap();
    assert!(dipped.n < clean.n);
    assert!((dipped.steady - clean.steady).abs() < 0.05);
    assert!((dipped.realtime - clean.realtime).abs() < 0.05);
    let short = samples(1.0, NOW - 50.0 * MINUTE, NOW, 20.0);
    assert_eq!(measure(&input(&short, &sessions), None).check.check, None);
}

#[test]
fn backtest_uses_each_historical_snapshot_and_expires_the_cache() {
    let start = NOW - 24.0 * HOUR_MS;
    let turn = NOW - 4.0 * HOUR_MS;
    let mut usage = samples(1.0, start, turn, 20.0);
    usage.extend(samples(3.0, turn + 5.0 * MINUTE, NOW, 40.25));
    let mut costs = spend(2.0, start, turn, 0.0);
    costs.extend(spend(6.0, turn + MINUTE, NOW, 40.0));
    let sessions = [Session {
        id: "agent",
        name: "Agent",
        costs: &costs,
    }];
    let current = input(&usage, &sessions);
    let first = measure(&current, None).check;
    let scored = first.check.unwrap();
    assert!(scored.n > 20 && scored.realtime < scored.steady);

    let recent = Input {
        now: NOW + 9.0 * MINUTE,
        ..current
    };
    assert_eq!(measure(&recent, Some(first)).check, first);
    let expired = Input {
        now: NOW + 10.0 * MINUTE,
        ..current
    };
    assert_eq!(measure(&expired, Some(first)).check.at, expired.now);
    let earlier = Input {
        now: NOW - MINUTE,
        ..current
    };
    assert_eq!(measure(&earlier, Some(first)).check.at, earlier.now);
    let next = Input {
        window: WeeklyWindow::from_reset(Some(RESET + WEEK_MS)),
        ..current
    };
    assert_eq!(measure(&next, Some(first)).check.check, None);

    let future = samples(8.0, NOW + 5.0 * MINUTE, NOW + HOUR_MS, 55.0);
    usage.extend(future);
    assert_eq!(measure(&input(&usage, &sessions), None).check, first);
}
