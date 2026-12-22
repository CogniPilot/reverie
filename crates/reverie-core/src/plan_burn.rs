//! Cost attribution and backtesting for subscription forecasts.
use crate::plan_pace::{
    BURN_WINDOW_MS, HOUR_MS, Sample, WeeklyWindow, burn_rate, hourly_slope, round,
};

mod conversion;
mod movement;
pub mod sampling;

pub use conversion::{Conversion, Tier, prior_conversion};
use conversion::{conversion, fit};
pub use movement::{MovePlan, MoveProjection, RateBasis, project_move};

const COST_HISTORY_MS: f64 = 26.0 * HOUR_MS;
const RATE_WINDOW_MS: f64 = 30.0 * 60_000.0;
const RATE_MIN_SPAN_MS: f64 = 10.0 * 60_000.0;
const CHECK_WINDOW_MS: f64 = 24.0 * HOUR_MS;
const CHECK_STEP_MS: f64 = 10.0 * 60_000.0;
const CHECK_SLACK_MS: f64 = 10.0 * 60_000.0;

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct CostSample {
    pub at: f64,
    pub cost: f64,
}

pub struct Session<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub costs: &'a [CostSample],
}

pub struct Input<'a> {
    pub label: &'a str,
    pub usage: &'a [Sample],
    pub sessions: &'a [Session<'a>],
    pub window: WeeklyWindow,
    pub now: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub mae_per_hour: f64,
    pub bias_per_hour: f64,
    pub n: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Check {
    pub realtime: f64,
    pub steady: f64,
    pub n: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CachedCheck {
    pub at: f64,
    pub week_reset: Option<f64>,
    pub check: Option<Check>,
}

pub struct Agent<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub usd_per_hour: Option<f64>,
    pub pct_per_hour: Option<f64>,
    pub share: Option<f64>,
}

pub struct Burn<'a> {
    pub conversion: Conversion,
    pub fit: Option<Fit>,
    pub check: CachedCheck,
    pub realtime_per_hour: f64,
    pub realtime_low: f64,
    pub realtime_high: f64,
    pub usd_per_hour: f64,
    pub agents: Vec<Agent<'a>>,
}

pub fn measure<'a>(input: &Input<'a>, cached: Option<CachedCheck>) -> Burn<'a> {
    let history = History::new(input);
    let conversion = conversion(&history, input.now);
    let rates: Vec<_> = history
        .costs
        .iter()
        .map(|cost| cost.rate(input.now))
        .collect();
    let usd = round(rates.iter().flatten().sum(), 3);
    let mut agents: Vec<_> = input
        .sessions
        .iter()
        .zip(rates)
        .map(|(session, rate)| Agent {
            id: session.id,
            name: session.name,
            usd_per_hour: rate,
            pct_per_hour: rate.map(|rate| round(rate * conversion.pct_per_usd, 2)),
            share: rate.filter(|_| usd > 0.0).map(|rate| round(rate / usd, 3)),
        })
        .collect();
    agents.sort_by(|left, right| {
        right
            .usd_per_hour
            .unwrap_or(-1.0)
            .total_cmp(&left.usd_per_hour.unwrap_or(-1.0))
    });
    Burn {
        conversion,
        fit: fit(&history, input.now, conversion.pct_per_usd),
        check: check(input, &history, cached),
        agents,
        usd_per_hour: usd,
        realtime_per_hour: round(usd * conversion.pct_per_usd, 2),
        realtime_low: round(usd * conversion.low, 2),
        realtime_high: round(usd * conversion.high, 2),
    }
}

struct History<'a> {
    weekly: Vec<&'a Sample>,
    costs: Vec<Costs<'a>>,
    tier: Option<Tier>,
    week_start: f64,
}

impl<'a> History<'a> {
    fn new(input: &Input<'a>) -> Self {
        let mut weekly: Vec<_> = input
            .usage
            .iter()
            .filter(|sample| !sample.misattributed && input.window.same_period(sample))
            .filter(|sample| input.window.start.is_none_or(|start| sample.at >= start))
            .collect();
        weekly.sort_by(|a, b| a.at.total_cmp(&b.at));
        Self {
            weekly,
            costs: input
                .sessions
                .iter()
                .map(|session| Costs::new(session.costs))
                .collect(),
            tier: conversion::tier(input.label),
            week_start: input.window.start.unwrap_or(f64::NEG_INFINITY),
        }
    }

    fn weekly(&self, from: f64, through: f64) -> &[&'a Sample] {
        range(&self.weekly, from, through, |sample| sample.at)
    }

    fn cost_used(&self, from: f64, through: f64) -> f64 {
        self.costs.iter().map(|cost| cost.used(from, through)).sum()
    }
}

struct Costs<'a>(Vec<&'a CostSample>);

impl<'a> Costs<'a> {
    fn new(samples: &'a [CostSample]) -> Self {
        let mut samples: Vec<_> = samples
            .iter()
            .filter(|sample| sample.cost.is_finite())
            .collect();
        samples.sort_by(|a, b| a.at.total_cmp(&b.at));
        Self(samples)
    }

    fn rate(&self, now: f64) -> Option<f64> {
        let recent = range(&self.0, now - RATE_WINDOW_MS, now, |sample| sample.at);
        if recent.is_empty() {
            return Some(0.0);
        }
        let after_restart = recent
            .windows(2)
            .rposition(|pair| pair[1].cost < pair[0].cost)
            .map_or(0, |position| position + 1);
        hourly_slope(
            &recent[after_restart..],
            |sample| (sample.at, sample.cost),
            RATE_MIN_SPAN_MS,
        )
        .map(|rate| round(rate, 3))
    }

    fn used(&self, from: f64, through: f64) -> f64 {
        range(&self.0, from, through, |sample| sample.at)
            .windows(2)
            .map(|pair| {
                let change = pair[1].cost - pair[0].cost;
                if change >= 0.0 { change } else { pair[1].cost }
            })
            .sum()
    }
}

fn range<T>(ordered: &[T], from: f64, through: f64, at: impl Fn(&T) -> f64) -> &[T] {
    let first = ordered.partition_point(|sample| at(sample) < from);
    let rest = &ordered[first..];
    &rest[..rest.partition_point(|sample| at(sample) <= through)]
}

fn check(input: &Input<'_>, history: &History<'_>, cached: Option<CachedCheck>) -> CachedCheck {
    cached
        .filter(|entry| {
            entry.week_reset == input.window.reset
                && (0.0..CHECK_STEP_MS).contains(&(input.now - entry.at))
        })
        .unwrap_or_else(|| CachedCheck {
            at: input.now,
            week_reset: input.window.reset,
            check: backtest(input, history),
        })
}

fn backtest(input: &Input<'_>, history: &History<'_>) -> Option<Check> {
    let readings = history.weekly(input.now - CHECK_WINDOW_MS, input.now);
    let mut last = f64::NEG_INFINITY;
    let mut realtime = 0.0;
    let mut steady = 0.0;
    let mut n = 0;
    for sample in readings {
        if sample.at - last < CHECK_STEP_MS {
            continue;
        }
        let Some((realtime_error, steady_error)) = score(input, history, readings, sample) else {
            continue;
        };
        realtime += realtime_error;
        steady += steady_error;
        n += 1;
        last = sample.at;
    }
    (n != 0).then(|| Check {
        realtime: round(realtime / n as f64, 2),
        steady: round(steady / n as f64, 2),
        n,
    })
}

fn score(
    input: &Input<'_>,
    history: &History<'_>,
    readings: &[&Sample],
    sample: &Sample,
) -> Option<(f64, f64)> {
    let horizon = sample.at + HOUR_MS;
    let candidates = range(
        readings,
        horizon - CHECK_SLACK_MS,
        horizon + CHECK_SLACK_MS,
        |sample| sample.at,
    );
    let distance = |candidate: &Sample| (candidate.at - sample.at - HOUR_MS).abs();
    let target = candidates
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    if target.weekly < sample.weekly {
        return None;
    }
    let steady = burn_rate(input.usage, sample.at, input.window)?;
    let usd: f64 = history
        .costs
        .iter()
        .map(|cost| cost.rate(sample.at))
        .sum::<Option<_>>()?;
    let factor = conversion(history, sample.at).pct_per_usd;
    let hours = (target.at - sample.at) / HOUR_MS;
    Some((
        (sample.weekly + hours * usd * factor - target.weekly).abs(),
        (sample.weekly + hours * steady - target.weekly).abs(),
    ))
}

#[cfg(test)]
mod tests;
