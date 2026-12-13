use super::{BURN_WINDOW_MS, COST_HISTORY_MS, Fit, HOUR_MS, History, round};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    One,
    Five,
    Twenty,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conversion {
    pub pct_per_usd: f64,
    pub low: f64,
    pub high: f64,
    pub learned: bool,
    pub tier: Option<Tier>,
}

/// Recognize the existing tier names, including "20 x" and labels with Max or Plus.
pub(super) fn tier(label: &str) -> Option<Tier> {
    let lower = label.to_lowercase();
    let words = lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    if names_multiplier(&lower, "20") {
        Some(Tier::Twenty)
    } else if names_multiplier(&lower, "5") || words.clone().any(|name| name == "max") {
        Some(Tier::Five)
    } else if words.clone().any(|name| matches!(name, "pro" | "plus")) {
        Some(Tier::One)
    } else {
        None
    }
}

fn names_multiplier(label: &str, digits: &str) -> bool {
    label.match_indices(digits).any(|(index, _)| {
        let tail = &label[index + digits.len()..];
        let tail = tail
            .strip_prefix(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
            .unwrap_or(tail);
        let after_x = tail.strip_prefix('x');
        !word_byte(index.checked_sub(1).and_then(|i| label.as_bytes().get(i)))
            && after_x.is_some_and(|tail| !word_byte(tail.as_bytes().first()))
    })
}

fn word_byte(byte: Option<&u8>) -> bool {
    byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

pub fn prior_conversion(label: &str) -> Conversion {
    estimate(tier(label), None)
}

pub(super) fn conversion(history: &History<'_>, now: f64) -> Conversion {
    let observation = [BURN_WINDOW_MS, COST_HISTORY_MS]
        .into_iter()
        .find_map(|span| {
            let weekly = history.weekly(now - span, now);
            let first = weekly.first()?;
            let last = weekly.last()?;
            let rise = last.weekly - first.weekly;
            if rise < 2.0 {
                return None;
            }
            let usd = history.cost_used(first.at, last.at);
            (usd >= 1.0).then_some((rise, usd))
        });
    estimate(history.tier, observation)
}

/// Both providers start at one weekly point per work unit on the 1x tier.
/// Combine that tier prior with the observed rise in log space.
fn estimate(tier: Option<Tier>, observation: Option<(f64, f64)>) -> Conversion {
    let multiple = match tier {
        Some(Tier::One) => 1.0,
        Some(Tier::Twenty) => 20.0,
        _ => 5.0,
    };
    let prior_mean = (1.0_f64 / multiple).ln();
    let prior_variance = if tier.is_some() { 3.0_f64 } else { 4.5_f64 }.ln().powi(2);
    let (mean, variance) = observation.map_or((prior_mean, prior_variance), |(rise, usd)| {
        let obs_variance = (0.7 / rise).powi(2) + 0.25_f64.powi(2);
        let precision = 1.0 / prior_variance + 1.0 / obs_variance;
        (
            (prior_mean / prior_variance + (rise / usd).ln() / obs_variance) / precision,
            1.0 / precision,
        )
    });
    let spread = variance.sqrt();
    Conversion {
        pct_per_usd: round(mean.exp(), 4),
        low: round((mean - spread).exp(), 4),
        high: round((mean + spread).exp(), 4),
        learned: observation.is_some(),
        tier,
    }
}

pub(super) fn fit(history: &History<'_>, now: f64, factor: f64) -> Option<Fit> {
    let from = (now - BURN_WINDOW_MS).max(history.week_start);
    let mut end = now;
    let mut errors = 0.0;
    let mut biases = 0.0;
    let mut n = 0;
    while end - HOUR_MS >= from - 1.0 && end > end - HOUR_MS {
        if let Some(error) = hourly_fit(history, end, factor) {
            errors += error.abs();
            biases += error;
            n += 1;
        }
        end -= HOUR_MS;
    }
    (n != 0).then(|| Fit {
        mae_per_hour: round(errors / n as f64, 2),
        bias_per_hour: round(biases / n as f64, 2),
        n,
    })
}

fn hourly_fit(history: &History<'_>, end: f64, factor: f64) -> Option<f64> {
    let from = end - HOUR_MS;
    let weekly = history.weekly(from, end);
    let first = weekly.get(weekly.partition_point(|sample| sample.at <= from))?;
    let last = weekly.last()?;
    let hours = (last.at - first.at) / HOUR_MS;
    let rise = last.weekly - first.weekly;
    if hours < 0.5 || rise < 0.0 {
        return None;
    }
    Some((factor * history.cost_used(first.at, last.at)) / hours - rise / hours)
}
