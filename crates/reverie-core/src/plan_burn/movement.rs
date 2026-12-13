use super::{Conversion, HOUR_MS, round};

#[derive(Clone, Copy)]
pub struct MovePlan {
    pub used: Option<f64>,
    pub realtime_rate: Option<f64>,
    pub steady_rate: Option<f64>,
    pub conversion: Conversion,
    pub budget_stop: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateBasis {
    Realtime,
    Steady,
    None,
}

pub struct MoveProjection {
    pub basis: RateBasis,
    pub used: Option<f64>,
    pub rate_now: f64,
    pub rate_after: f64,
    pub end_now: Option<f64>,
    pub end_after: Option<f64>,
    pub end_after_low: Option<f64>,
    pub end_after_high: Option<f64>,
    pub runs_out_after: Option<f64>,
}

/// Project the change in this account's weekly usage from a session joining
/// (positive work) or leaving (negative work) at the given hourly rate.
pub fn project_move(plan: MovePlan, work_per_hour: f64, now: f64) -> MoveProjection {
    let (rate_now, basis) = plan
        .realtime_rate
        .map(|rate| (rate, RateBasis::Realtime))
        .or_else(|| plan.steady_rate.map(|rate| (rate, RateBasis::Steady)))
        .unwrap_or((0.0, RateBasis::None));
    let change = |factor: f64| (rate_now + work_per_hour * factor).max(0.0);
    let rate_after = change(plan.conversion.pct_per_usd);
    let budget = plan.used.zip(
        plan.budget_stop
            .map(|stop| ((stop - now) / HOUR_MS).max(0.0)),
    );
    let end = |rate: f64| budget.map(|(used, hours)| round((used + rate * hours).min(100.0), 1));
    let runs_out_after = budget
        .filter(|(used, hours)| rate_after > 0.0 && used + rate_after * hours > 100.0)
        .map(|(used, _)| now + (((100.0 - used) / rate_after) * HOUR_MS).max(0.0));
    let (low, high) = if work_per_hour < 0.0 {
        (plan.conversion.high, plan.conversion.low)
    } else {
        (plan.conversion.low, plan.conversion.high)
    };
    MoveProjection {
        basis,
        used: plan.used,
        rate_now,
        rate_after,
        end_now: end(rate_now),
        end_after: end(rate_after),
        end_after_low: end(change(low)),
        end_after_high: end(change(high)),
        runs_out_after,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(used: f64, rate: f64, factor: f64) -> MovePlan {
        MovePlan {
            used: Some(used),
            realtime_rate: None,
            steady_rate: Some(rate),
            conversion: Conversion {
                pct_per_usd: factor,
                low: factor / 1.5,
                high: factor * 1.5,
                learned: false,
                tier: None,
            },
            budget_stop: Some(10.0 * HOUR_MS),
        }
    }

    #[test]
    fn converts_each_side_in_its_own_units_and_reverses_the_leaving_band() {
        let from = project_move(plan(60.0, 3.0, 0.5), -4.0, 0.0);
        let to = project_move(plan(20.0, 0.5, 0.125), 4.0, 0.0);
        assert_eq!(from.basis, RateBasis::Steady);
        assert_eq!(from.end_now, Some(90.0));
        assert_eq!(from.end_after, Some(70.0));
        assert_eq!(to.end_now, Some(25.0));
        assert_eq!(to.end_after, Some(30.0));
        for side in [from, to] {
            assert!(side.end_after_low < side.end_after);
            assert!(side.end_after_high > side.end_after);
        }
    }

    #[test]
    fn clamps_negative_rates_and_keeps_the_runout_time_at_the_capped_end() {
        let from = project_move(plan(50.0, 1.0, 0.5), -10.0, 0.0);
        assert_eq!(from.rate_after, 0.0);
        let to = project_move(plan(90.0, 1.0, 0.5), 10.0, 0.0);
        assert_eq!(to.end_after, Some(100.0));
        assert_eq!(to.runs_out_after, Some(10.0 / 6.0 * HOUR_MS));
        let expired = project_move(plan(90.0, 1.0, 0.5), 10.0, 11.0 * HOUR_MS);
        assert_eq!(expired.end_after, Some(90.0));
        assert_eq!(expired.runs_out_after, None);
    }

    #[test]
    fn a_reported_zero_rate_takes_precedence_over_the_steady_slope() {
        let input = MovePlan {
            realtime_rate: Some(0.0),
            budget_stop: None,
            ..plan(30.0, 3.0, 0.5)
        };
        let projected = project_move(input, 4.0, 0.0);
        assert_eq!(projected.basis, RateBasis::Realtime);
        assert_eq!(projected.rate_now, 0.0);
        assert_eq!(projected.rate_after, 2.0);
        assert_eq!(projected.end_after, None);
    }
}
