//! Projections for displayed subscription usage. Admission to start work is
//! assessed separately using a fresh provider reading in `plan_quota`.

mod history;

pub use history::{Point, Sample, WeeklyWindow, burn_rate, history_points};
use std::cmp::Ordering;

pub(crate) const HOUR_MS: f64 = 3_600_000.0;
pub const WEEK_MS: f64 = 7.0 * 24.0 * HOUR_MS;
pub const BURN_WINDOW_MS: f64 = 6.0 * HOUR_MS;
const MIN_AVERAGE_HOURS: f64 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UsageWindow {
    pub used_percent: Option<f64>,
    pub reset_at: Option<f64>,
}

pub struct ForecastInput<'a> {
    pub signed_in: bool,
    pub five_hour: Option<UsageWindow>,
    pub seven_day: Option<UsageWindow>,
    pub samples: &'a [Sample],
    pub banked_expiry: Option<f64>,
    pub now: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recommendation {
    Push,
    Steady,
    Ease,
    Stop,
    Login,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BurnBasis {
    Recent,
    Average,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Forecast {
    pub five_hour: Option<f64>,
    pub five_hour_reset: Option<f64>,
    pub weekly: Option<f64>,
    pub window: WeeklyWindow,
    pub budget_stop: Option<f64>,
    pub elapsed: Option<f64>,
    pub pace: Option<f64>,
    pub burn_per_hour: Option<f64>,
    pub burn_basis: Option<BurnBasis>,
    pub remaining_pct: Option<f64>,
    pub hours_to_reset: Option<f64>,
    pub sustainable_pct_per_hour: Option<f64>,
    pub projected: Option<f64>,
    pub runs_out_at: Option<f64>,
    pub recommendation: Recommendation,
}

/// A display recommendation uses the lowest weekly pace, then the emptiest
/// five-hour window. This ranks candidates for review by the caller.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SuggestionPriority {
    pace: f64,
    five_hour: f64,
}

impl SuggestionPriority {
    pub fn compare(self, other: Self) -> Ordering {
        self.pace
            .partial_cmp(&other.pace)
            .unwrap_or(Ordering::Equal)
            .then_with(|| {
                self.five_hour
                    .partial_cmp(&other.five_hour)
                    .unwrap_or(Ordering::Equal)
            })
    }
}

impl Forecast {
    pub fn suggestion_priority(self) -> Option<SuggestionPriority> {
        (!matches!(
            self.recommendation,
            Recommendation::Login | Recommendation::Stop
        ))
        .then_some(SuggestionPriority {
            pace: self.pace.unwrap_or(0.0),
            five_hour: self.five_hour.unwrap_or(0.0),
        })
    }
}

pub fn forecast(input: &ForecastInput<'_>) -> Forecast {
    let five_hour = usage(input.five_hour);
    let weekly = usage(input.seven_day);
    let window = WeeklyWindow::from_reset(reset(input.seven_day));
    let budget_stop = window.reset.map(|end| {
        input
            .banked_expiry
            .filter(|expiry| expiry.is_finite() && *expiry > input.now)
            .map_or(end, |expiry| end.min(expiry))
    });
    let elapsed = window
        .start
        .map(|start| round1(((input.now - start) / WEEK_MS * 100.0).clamp(0.0, 100.0)));
    let pace = weekly
        .zip(elapsed)
        .map(|(used, elapsed)| round1(used - elapsed));
    let recent = burn_rate(input.samples, input.now, window);
    let budget = weekly
        .zip(window.start)
        .zip(budget_stop)
        .map(|((used, start), stop)| budget_forecast(used, start, stop, input.now, recent));
    Forecast {
        five_hour,
        five_hour_reset: reset(input.five_hour),
        weekly,
        window,
        budget_stop,
        elapsed,
        pace,
        burn_per_hour: recent,
        burn_basis: budget.as_ref().and_then(|value| value.basis),
        remaining_pct: budget.as_ref().map(|value| value.remaining),
        hours_to_reset: budget.as_ref().map(|value| value.hours_to_reset),
        sustainable_pct_per_hour: budget.as_ref().and_then(|value| value.sustainable),
        projected: budget.as_ref().and_then(|value| value.projected),
        runs_out_at: budget.and_then(|value| value.runs_out_at),
        recommendation: recommend(input.signed_in, five_hour, weekly, pace),
    }
}

fn usage(window: Option<UsageWindow>) -> Option<f64> {
    window?
        .used_percent
        .filter(|value| value.is_finite())
        .map(round1)
}

fn reset(window: Option<UsageWindow>) -> Option<f64> {
    window?.reset_at.filter(|value| value.is_finite())
}

struct BudgetForecast {
    basis: Option<BurnBasis>,
    remaining: f64,
    hours_to_reset: f64,
    sustainable: Option<f64>,
    projected: Option<f64>,
    runs_out_at: Option<f64>,
}

fn budget_forecast(
    used: f64,
    start: f64,
    stop: f64,
    now: f64,
    recent: Option<f64>,
) -> BudgetForecast {
    let hours_left = ((stop - now) / HOUR_MS).max(0.0);
    let hours_in = ((now - start) / HOUR_MS).max(0.0);
    let estimate = recent
        .map(|rate| (rate, BurnBasis::Recent))
        .or_else(|| (hours_in >= MIN_AVERAGE_HOURS).then(|| (used / hours_in, BurnBasis::Average)));
    let remaining = round1((100.0 - used).max(0.0));
    let projected = estimate.map(|(rate, _)| round1(used + rate * hours_left));
    let runs_out_at = estimate
        .zip(projected)
        .filter(|((rate, _), projected)| *rate > 0.0 && *projected > 100.0)
        .map(|((rate, _), _)| now + (((100.0 - used) / rate) * HOUR_MS).max(0.0));
    BudgetForecast {
        basis: estimate.map(|(_, basis)| basis),
        remaining,
        hours_to_reset: round1(hours_left),
        sustainable: (hours_left > 0.0).then(|| round1(remaining / hours_left)),
        projected,
        runs_out_at,
    }
}

pub fn recommend(
    signed_in: bool,
    five_hour: Option<f64>,
    weekly: Option<f64>,
    pace: Option<f64>,
) -> Recommendation {
    if !signed_in {
        return Recommendation::Login;
    }
    if five_hour.is_some_and(|value| value >= 95.0) || weekly.is_some_and(|value| value >= 100.0) {
        return Recommendation::Stop;
    }
    match pace {
        Some(value) if value > 15.0 => Recommendation::Ease,
        Some(value) if value < -15.0 => Recommendation::Push,
        None if weekly.is_none() && five_hour.is_none() => Recommendation::Unknown,
        _ => Recommendation::Steady,
    }
}

fn round1(value: f64) -> f64 {
    round(value, 1)
}

pub(crate) fn round(value: f64, places: i32) -> f64 {
    // Keep the historical API's rounding toward positive infinity at a tie.
    let scale = 10.0_f64.powi(places);
    let scaled = value * scale;
    let lower = scaled.floor();
    (if scaled - lower >= 0.5 {
        lower + 1.0
    } else {
        lower
    }) / scale
}

pub(crate) fn hourly_slope<T>(
    samples: &[T],
    point: impl Fn(&T) -> (f64, f64),
    min_span: f64,
) -> Option<f64> {
    let first = point(samples.first()?).0;
    if point(samples.last()?).0 - first < min_span {
        return None;
    }
    let count = samples.len() as f64;
    let mean_x = samples
        .iter()
        .map(|sample| point(sample).0 - first)
        .sum::<f64>()
        / count;
    let mean_y = samples.iter().map(|sample| point(sample).1).sum::<f64>() / count;
    let mut cross = 0.0;
    let mut squares = 0.0;
    for sample in samples {
        let (at, value) = point(sample);
        let offset = at - first - mean_x;
        cross += offset * (value - mean_y);
        squares += offset * offset;
    }
    (squares != 0.0).then(|| ((cross / squares) * HOUR_MS).max(0.0))
}

#[cfg(test)]
mod tests;
