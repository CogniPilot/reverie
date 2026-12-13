use super::{BURN_WINDOW_MS, HOUR_MS, WEEK_MS, round1};

const SAME_RESET_MS: f64 = 5.0 * 60_000.0;
const BURN_JUMP: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: f64,
    pub weekly: f64,
    pub reset_at: Option<f64>,
    pub misattributed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeeklyWindow {
    pub start: Option<f64>,
    pub reset: Option<f64>,
}

impl WeeklyWindow {
    pub fn from_reset(reset: Option<f64>) -> Self {
        Self {
            start: reset.map(|end| end - WEEK_MS),
            reset,
        }
    }

    pub fn same_period(self, sample: &Sample) -> bool {
        self.reset
            .zip(sample.reset_at)
            .is_none_or(|(reset, reported)| {
                !reported.is_finite() || (reported - reset).abs() <= SAME_RESET_MS
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub at: f64,
    pub used: f64,
    pub rate: Option<f64>,
    pub projected: Option<f64>,
}

pub fn burn_rate(samples: &[Sample], now: f64, window: WeeklyWindow) -> Option<f64> {
    let from = (now - BURN_WINDOW_MS).max(window.start.unwrap_or(f64::NEG_INFINITY));
    let mut recent: Vec<_> = samples
        .iter()
        .filter(|sample| {
            (from..=now).contains(&sample.at) && !sample.misattributed && window.same_period(sample)
        })
        .collect();
    recent.sort_by(|a, b| a.at.total_cmp(&b.at));
    let after_break = recent
        .windows(2)
        .rposition(|pair| {
            let rise = pair[1].weekly - pair[0].weekly;
            rise < 0.0 || (rise >= BURN_JUMP && pair[1].at - pair[0].at <= HOUR_MS)
        })
        .map_or(0, |position| position + 1);
    slope(&recent[after_break..])
}

fn slope(samples: &[&Sample]) -> Option<f64> {
    let first = samples.first()?.at;
    if samples.last()?.at - first < HOUR_MS {
        return None;
    }
    let count = samples.len() as f64;
    let mean_x = samples.iter().map(|sample| sample.at - first).sum::<f64>() / count;
    let mean_y = samples.iter().map(|sample| sample.weekly).sum::<f64>() / count;
    let mut cross = 0.0;
    let mut squares = 0.0;
    for sample in samples {
        let offset = sample.at - first - mean_x;
        cross += offset * (sample.weekly - mean_y);
        squares += offset * offset;
    }
    (squares != 0.0).then(|| round1(((cross / squares) * HOUR_MS).max(0.0)))
}

pub fn history_points(samples: &[Sample], window: WeeklyWindow) -> Vec<Point> {
    let visible: Vec<_> = samples
        .iter()
        .copied()
        .filter(|sample| {
            !sample.misattributed && window.start.is_none_or(|start| sample.at >= start)
        })
        .collect();
    let ordered = visible.windows(2).all(|pair| pair[1].at >= pair[0].at);
    let mut first = 0;
    visible
        .iter()
        .enumerate()
        .map(|(index, sample)| {
            if ordered {
                let from = sample.at - BURN_WINDOW_MS;
                first += visible[first..index].partition_point(|previous| previous.at < from);
            }
            let rate = burn_rate(&visible[first..=index], sample.at, window);
            let projected = rate.zip(window.reset).map(|(slope, reset)| {
                round1(sample.weekly + slope * (reset - sample.at) / HOUR_MS)
            });
            Point {
                at: sample.at,
                used: sample.weekly,
                rate,
                projected,
            }
        })
        .collect()
}
