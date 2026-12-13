//! Usage projections and placement decisions for moves ahead of a plan limit.
use crate::plan_pace::{HOUR_MS, round};
use std::cmp::Ordering;

const FIVE_HOURS: f64 = 5.0 * HOUR_MS;
const UNKNOWN_IDLE: f64 = 9_007_199_254_740_991.0;

#[derive(Clone, Copy)]
pub struct Timing {
    pub now: f64,
    pub lost_ms: f64,
    pub min_five_hour_open_ms: f64,
}

#[derive(Clone, Copy, Default)]
pub struct Readings {
    pub weekly: Option<f64>,
    pub weekly_reset_at: Option<f64>,
    pub weekly_per_hour: Option<f64>,
    pub five_hour: Option<f64>,
    pub five_hour_reset_at: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projection {
    pub used: f64,
    pub reset_at: f64,
    pub per_hour: f64,
    pub projected: f64,
    pub runs_out_at: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    Weekly,
    FiveHour,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShortWindow {
    pub window: Window,
    pub runs_out_at: f64,
    pub reset_at: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Forecast {
    pub weekly: Option<Projection>,
    pub five_hour: Option<Projection>,
    pub short: Option<ShortWindow>,
}

fn project(used: f64, per_hour: f64, reset_at: f64, now: f64) -> Projection {
    let hours = ((reset_at - now) / HOUR_MS).max(0.0);
    let projected = used + per_hour * hours;
    let runs_out_at = (per_hour > 0.0 && projected > 100.0)
        .then(|| now + (100.0 - used).max(0.0) / per_hour * HOUR_MS);
    Projection {
        used,
        reset_at,
        per_hour: round(per_hour, 1),
        projected: round(projected, 1),
        runs_out_at,
    }
}

impl Readings {
    fn weekly(self, now: f64) -> Option<Projection> {
        let reset = self.weekly_reset_at.filter(|reset| *reset > now)?;
        let rate = self.weekly_per_hour.filter(|rate| *rate >= 0.0)?;
        Some(project(self.weekly?, rate, reset, now))
    }

    fn five_hour(self, timing: Timing) -> Option<Projection> {
        let reset = self.five_hour_reset_at?;
        if reset <= timing.now || reset - timing.now > FIVE_HOURS {
            return None;
        }
        let open = timing.now - (reset - FIVE_HOURS);
        if open < timing.min_five_hour_open_ms {
            return None;
        }
        let used = self.five_hour?;
        Some(project(used, used / (open / HOUR_MS), reset, timing.now))
    }

    pub fn forecast(self, timing: Timing) -> Forecast {
        let weekly = self.weekly(timing.now);
        let five_hour = self.five_hour(timing);
        let short = [
            short_of(Window::Weekly, weekly, timing),
            short_of(Window::FiveHour, five_hour, timing),
        ]
        .into_iter()
        .flatten()
        .min_by(|a, b| {
            a.runs_out_at
                .partial_cmp(&b.runs_out_at)
                .unwrap_or(Ordering::Equal)
        });
        Forecast {
            weekly,
            five_hour,
            short,
        }
    }
}

fn short_of(window: Window, input: Option<Projection>, timing: Timing) -> Option<ShortWindow> {
    let input = input?;
    let runs_out_at = input.runs_out_at?;
    (input.reset_at - runs_out_at > timing.lost_ms).then_some(ShortWindow {
        window,
        runs_out_at,
        reset_at: input.reset_at,
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Share {
    pub weekly: f64,
    pub five_hour: f64,
}

impl Share {
    pub fn scaled(self, factor: f64) -> Self {
        Self {
            weekly: self.weekly * factor,
            five_hour: self.five_hour * factor,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    pub need: u64,
    pub moved: u64,
    pub share: Share,
}

impl Forecast {
    pub fn share(self, occupants: u64) -> Share {
        let people = occupants.max(1) as f64;
        Share {
            weekly: self.weekly.map_or(0.0, |window| window.per_hour) / people,
            five_hour: self.five_hour.map_or(0.0, |window| window.per_hour) / people,
        }
    }

    pub fn spread(self, on: u64, moved: u64, timing: Timing) -> Option<Spread> {
        self.short?;
        let occupants = on.checked_add(moved).filter(|total| *total > 0)?;
        Some(Spread {
            need: self.moves_needed(occupants, timing),
            moved,
            share: self.share(occupants),
        })
    }

    fn moves_needed(self, occupants: u64, timing: Timing) -> u64 {
        // Each additional departure only decreases the forecast rate. The
        // final employee is always sufficient, including a rounded zero rate.
        let (mut first, mut last) = (1, occupants);
        while first < last {
            let leave = first + (last - first) / 2;
            let scale = (occupants - leave) as f64 / occupants as f64;
            if self.still_short(scale, timing) {
                first = leave + 1;
            } else {
                last = leave;
            }
        }
        first
    }

    fn still_short(self, scale: f64, timing: Timing) -> bool {
        let scaled = |window: Projection| {
            project(
                window.used,
                window.per_hour * scale,
                window.reset_at,
                timing.now,
            )
        };
        short_of(Window::Weekly, self.weekly.map(scaled), timing).is_some()
            || short_of(Window::FiveHour, self.five_hour.map(scaled), timing).is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FitRefusal {
    MissingUsage,
    MissingWeeklyReset,
    WeeklyRoom { projected: f64 },
    FiveHourRoom { projected: f64 },
}

pub fn fit(
    readings: Readings,
    share: Share,
    timing: Timing,
    room_weekly: f64,
    room_five_hour: f64,
) -> Result<(), FitRefusal> {
    let (week_used, five_used) = readings
        .weekly
        .zip(readings.five_hour)
        .ok_or(FitRefusal::MissingUsage)?;
    let reset = readings
        .weekly_reset_at
        .filter(|reset| *reset > timing.now)
        .ok_or(FitRefusal::MissingWeeklyReset)?;
    let weekly = project(
        week_used,
        readings.weekly_per_hour.unwrap_or(0.0) + share.weekly,
        reset,
        timing.now,
    );
    if weekly.projected >= room_weekly {
        return Err(FitRefusal::WeeklyRoom {
            projected: round(weekly.projected, 0),
        });
    }
    let five = if let Some(reset) = readings
        .five_hour_reset_at
        .filter(|reset| *reset > timing.now)
    {
        let own = readings.five_hour(timing).map_or(0.0, |row| row.per_hour);
        project(five_used, own + share.five_hour, reset, timing.now)
    } else {
        project(0.0, share.five_hour, timing.now + FIVE_HOURS, timing.now)
    };
    if five.projected >= room_five_hour {
        return Err(FitRefusal::FiveHourRoom {
            projected: round(five.projected, 0),
        });
    }
    Ok(())
}

pub struct Employee<'a> {
    pub id: &'a str,
    pub coordinator: bool,
    pub idle_since: Option<f64>,
}

pub fn disruption_order(people: &[Employee<'_>]) -> Vec<usize> {
    let mut order: Vec<_> = (0..people.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&people[a], &people[b]);
        let idle = |row: &Employee<'_>| row.idle_since.unwrap_or(UNKNOWN_IDLE);
        a.coordinator
            .cmp(&b.coordinator)
            .then_with(|| idle(a).partial_cmp(&idle(b)).unwrap_or(Ordering::Equal))
            .then_with(|| a.id.encode_utf16().cmp(b.id.encode_utf16()))
    });
    order
}

#[cfg(test)]
mod tests;
