//! Observation-only input for forecasting and checking a plan rebalance.
use reverie_core::plan_rebalance::{
    self, Employee, FitRefusal, Forecast, Projection, Readings, Share, Spread, Timing, Window,
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Project {
        policy: Policy,
        plans: Vec<Option<Plan>>,
    },
    Fit {
        policy: Policy,
        plans: Vec<Option<Transfer>>,
        employees: Option<Vec<Person>>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    lost_ms: f64,
    min_five_hour_open_ms: f64,
}

impl Policy {
    pub fn at(&self, now: f64) -> Timing {
        Timing {
            now,
            lost_ms: self.lost_ms,
            min_five_hour_open_ms: self.min_five_hour_open_ms,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Clock {
    weekly_reset_at: Option<f64>,
    weekly_per_hour: Option<f64>,
    five_hour_reset_at: Option<f64>,
}

impl Clock {
    fn observed(&self, weekly: Option<f64>, five_hour: Option<f64>) -> Readings {
        Readings {
            weekly,
            five_hour,
            weekly_reset_at: self.weekly_reset_at,
            weekly_per_hour: self.weekly_per_hour,
            five_hour_reset_at: self.five_hour_reset_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Plan {
    clock: Clock,
    on: u64,
    moved: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Person {
    id: String,
    coordinator: bool,
    idle_since: Option<f64>,
}

impl Plan {
    pub fn project(&self, readings: (Option<f64>, Option<f64>), timing: Timing) -> View {
        let forecast = self.clock.observed(readings.0, readings.1).forecast(timing);
        let spread = forecast.spread(self.on, self.moved, timing);
        View {
            forecast: forecast.into(),
            spread: spread.map(Into::into),
        }
    }
}

pub fn move_order(people: &[Person]) -> Vec<usize> {
    let employees: Vec<_> = people
        .iter()
        .map(|person| Employee {
            id: &person.id,
            coordinator: person.coordinator,
            idle_since: person.idle_since,
        })
        .collect();
    plan_rebalance::disruption_order(&employees)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Transfer {
    clock: Clock,
    incoming: Incoming,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Incoming {
    Departure {
        provider: String,
        share: Rate,
        arrived: u64,
    },
    Return {
        from: Option<Source>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Source {
    clock: Clock,
    weekly: Option<f64>,
    five_hour: Option<f64>,
    occupants: u64,
}

impl Transfer {
    pub fn refusal(
        &self,
        target: &reverie_core::plan_fallback::Candidate<'_>,
        timing: Timing,
        policy: &reverie_core::plan_fallback::Policy,
    ) -> Option<String> {
        let share = match &self.incoming {
            Incoming::Departure { provider, .. } if target.provider != provider => {
                return Some(
                    "another provider: a move ahead of a limit keeps the conversation".into(),
                );
            }
            Incoming::Departure { share, arrived, .. } => {
                Share::from(share).scaled(1.0 + *arrived as f64)
            }
            Incoming::Return { from } => from.as_ref().map_or(Share::default(), |source| {
                source
                    .clock
                    .observed(source.weekly, source.five_hour)
                    .forecast(timing)
                    .share(source.occupants)
            }),
        };
        let readings = self.clock.observed(target.weekly, target.five_hour);
        plan_rebalance::fit(
            readings,
            share,
            timing,
            policy.room_weekly,
            policy.room_five_hour,
        )
        .err()
        .map(fit_reason)
    }
}

fn fit_reason(reason: FitRefusal) -> String {
    match reason {
        FitRefusal::MissingUsage => "the office has no recent usage reading of it".into(),
        FitRefusal::MissingWeeklyReset => "its weekly reset is not known".into(),
        FitRefusal::WeeklyRoom { projected } => {
            format!("with them it would reach about {projected} % of its week before the reset")
        }
        FitRefusal::FiveHourRoom { projected } => {
            format!("with them it would reach about {projected} % of its five-hour window")
        }
    }
}

#[derive(Serialize)]
pub struct View {
    forecast: ForecastView,
    spread: Option<SpreadView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ForecastView {
    #[serde(skip_serializing_if = "Option::is_none")]
    weekly: Option<ProjectedWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    five_hour: Option<ProjectedWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    short: Option<ShortWindow>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectedWindow {
    used: f64,
    reset_at: f64,
    per_hour: f64,
    projected: f64,
    runs_out_at: Option<f64>,
}

impl From<Projection> for ProjectedWindow {
    fn from(window: Projection) -> Self {
        Self {
            used: window.used,
            reset_at: window.reset_at,
            per_hour: window.per_hour,
            projected: window.projected,
            runs_out_at: window.runs_out_at,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShortWindow {
    window: &'static str,
    runs_out_at: f64,
    reset_at: f64,
}

impl From<Forecast> for ForecastView {
    fn from(value: Forecast) -> Self {
        Self {
            weekly: value.weekly.map(Into::into),
            five_hour: value.five_hour.map(Into::into),
            short: value.short.map(|short| ShortWindow {
                window: match short.window {
                    Window::Weekly => "weekly",
                    Window::FiveHour => "five-hour",
                },
                runs_out_at: short.runs_out_at,
                reset_at: short.reset_at,
            }),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rate {
    weekly: f64,
    five_hour: f64,
}

impl From<&Rate> for Share {
    fn from(rate: &Rate) -> Self {
        Self {
            weekly: rate.weekly,
            five_hour: rate.five_hour,
        }
    }
}

#[derive(Serialize)]
struct SpreadView {
    need: u64,
    moved: u64,
    share: Rate,
}

impl From<Spread> for SpreadView {
    fn from(spread: Spread) -> Self {
        Self {
            need: spread.need,
            moved: spread.moved,
            share: Rate {
                weekly: spread.share.weekly,
                five_hour: spread.share.five_hour,
            },
        }
    }
}
