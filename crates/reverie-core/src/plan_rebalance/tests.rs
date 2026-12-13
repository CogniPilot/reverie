use super::*;

const NOW: f64 = 1_790_000_000_000.0;
const TIMING: Timing = Timing {
    now: NOW,
    lost_ms: HOUR_MS / 2.0,
    min_five_hour_open_ms: HOUR_MS / 2.0,
};

fn plan() -> Readings {
    Readings {
        weekly: Some(70.0),
        weekly_per_hour: Some(0.9),
        weekly_reset_at: Some(NOW + 60.0 * HOUR_MS),
        five_hour: Some(0.0),
        five_hour_reset_at: None,
    }
}

#[test]
fn projects_both_windows_and_chooses_the_earliest_meaningful_loss() {
    let mut observed = plan();
    observed.five_hour = Some(40.0);
    observed.five_hour_reset_at = Some(NOW + 4.0 * HOUR_MS);
    let forecast = observed.forecast(TIMING);
    assert_eq!(forecast.weekly.unwrap().projected, 124.0);
    assert_eq!(forecast.five_hour.unwrap().projected, 200.0);
    assert_eq!(forecast.short.unwrap().window, Window::FiveHour);
    observed.five_hour_reset_at = Some(NOW + 4.75 * HOUR_MS);
    observed.weekly_per_hour = None;
    assert_eq!(observed.forecast(TIMING), Forecast::default());
    observed.five_hour_reset_at = None;
    observed.weekly = Some(99.0);
    observed.weekly_per_hour = Some(2.0);
    observed.weekly_reset_at = Some(NOW + HOUR_MS);
    assert_eq!(observed.forecast(TIMING).short, None);
}

#[test]
fn spread_counts_late_samples_and_finds_the_first_sufficient_departure() {
    let forecast = plan().forecast(TIMING);
    assert_eq!(
        forecast.spread(2, 1, TIMING),
        Some(Spread {
            need: 2,
            moved: 1,
            share: Share {
                weekly: 0.3,
                five_hour: 0.0
            },
        })
    );
    assert_eq!(forecast.spread(0, 0, TIMING), None);
    assert_eq!(forecast.spread(1, 0, TIMING).unwrap().need, 1);
    for occupants in 1..=500 {
        let expected = (1..occupants)
            .find(|&left| {
                !forecast.still_short((occupants - left) as f64 / occupants as f64, TIMING)
            })
            .unwrap_or(occupants);
        assert_eq!(
            forecast.spread(occupants, 0, TIMING).unwrap().need,
            expected
        );
    }
}

#[test]
fn transfer_checks_both_windows_from_the_same_observation() {
    let mut observed = plan();
    let share = Share {
        weekly: 0.3,
        five_hour: 20.0,
    };
    assert_eq!(
        fit(observed, share, TIMING, 90.0, 80.0),
        Err(FitRefusal::WeeklyRoom { projected: 142.0 })
    );
    observed.weekly = Some(10.0);
    observed.weekly_per_hour = None;
    assert_eq!(
        fit(observed, share, TIMING, 90.0, 80.0),
        Err(FitRefusal::FiveHourRoom { projected: 100.0 })
    );
    observed.five_hour_reset_at = Some(NOW + 4.9 * HOUR_MS);
    assert_eq!(fit(observed, share.scaled(0.5), TIMING, 90.0, 80.0), Ok(()));
    observed.weekly_reset_at = None;
    assert_eq!(
        fit(observed, share, TIMING, 90.0, 80.0),
        Err(FitRefusal::MissingWeeklyReset)
    );
    observed.five_hour = None;
    assert_eq!(
        fit(observed, share, TIMING, 90.0, 80.0),
        Err(FitRefusal::MissingUsage)
    );
}

#[test]
fn prefers_non_coordinators_then_longer_idle_then_utf16_id() {
    let person = |id, coordinator, idle_since| Employee {
        id,
        coordinator,
        idle_since,
    };
    let rows = [
        person("coordinator", true, Some(1.0)),
        person("unknown", false, None),
        person("\u{e000}", false, Some(2.0)),
        person("😀", false, Some(2.0)),
        person("longest", false, Some(0.0)),
    ];
    assert_eq!(disruption_order(&rows), [4, 3, 2, 1, 0]);
}
