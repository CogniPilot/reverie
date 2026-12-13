//! Usage forecast input from the provider adapters and the existing Plans API
//! projection. Reset and observation times are already in epoch milliseconds.
use crate::plan_burn_v1;
use crate::subscription_profiles_v1::Provider;
use reverie_core::plan_burn::{MoveProjection, RateBasis};
use reverie_core::plan_pace::{BurnBasis, Forecast, Point, Recommendation, UsageWindow};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Window {
    pub used_percent: Option<f64>,
    pub reset_at: Option<f64>,
}

impl From<&Window> for UsageWindow {
    fn from(window: &Window) -> Self {
        Self {
            used_percent: window.used_percent,
            reset_at: window.reset_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub account: String,
    pub provider: Option<Provider>,
    #[serde(default)]
    pub label: String,
    pub signed_in: bool,
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    pub banked_expiry: Option<f64>,
    pub allow_saved_reading: bool,
    pub include_points: bool,
    pub burn: Option<plan_burn_v1::Request>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub pace: Pace,
    pub saved_reading_at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<PlotPoint>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_burn: Option<plan_burn_v1::Report>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub burn_cache: Option<plan_burn_v1::Cache>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveRequest {
    pub session_id: String,
    pub to_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveReceipt {
    pub session_id: String,
    pub usd_per_hour: f64,
    pub from: MoveSide,
    pub to: MoveSide,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveSide {
    pub id: String,
    pub label: String,
    pub conversion: plan_burn_v1::Conversion,
    #[serde(flatten)]
    pub projection: MoveValues,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveValues {
    rate_basis: &'static str,
    used: Option<f64>,
    rate_now: f64,
    rate_after: f64,
    end_now: Option<f64>,
    end_after: Option<f64>,
    end_after_low: Option<f64>,
    end_after_high: Option<f64>,
    runs_out_after: Option<f64>,
}

impl From<MoveProjection> for MoveValues {
    fn from(value: MoveProjection) -> Self {
        let rate_basis = match value.basis {
            RateBasis::Realtime => "realtime",
            RateBasis::Steady => "steady",
            RateBasis::None => "none",
        };
        Self {
            rate_basis,
            used: value.used,
            rate_now: value.rate_now,
            rate_after: value.rate_after,
            end_now: value.end_now,
            end_after: value.end_after,
            end_after_low: value.end_after_low,
            end_after_high: value.end_after_high,
            runs_out_after: value.runs_out_after,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlotPoint {
    pub t: f64,
    pub used: f64,
    pub rate: Option<f64>,
    pub proj: Option<f64>,
}

impl From<Point> for PlotPoint {
    fn from(point: Point) -> Self {
        Self {
            t: point.at,
            used: point.used,
            rate: point.rate,
            proj: point.projected,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pace {
    pub five_hour: Option<f64>,
    pub five_hour_reset: Option<f64>,
    pub weekly: Option<f64>,
    pub week_start: Option<f64>,
    pub week_reset: Option<f64>,
    pub budget_stop: Option<f64>,
    pub elapsed: Option<f64>,
    pub pace: Option<f64>,
    pub burn_per_hour: Option<f64>,
    pub burn_basis: Option<&'static str>,
    pub remaining_pct: Option<f64>,
    pub hours_to_reset: Option<f64>,
    pub sustainable_pct_per_hour: Option<f64>,
    pub projected: Option<f64>,
    pub runs_out_at: Option<f64>,
    pub recommendation: &'static str,
}

impl From<Forecast> for Pace {
    fn from(value: Forecast) -> Self {
        Self {
            five_hour: value.five_hour,
            five_hour_reset: value.five_hour_reset,
            weekly: value.weekly,
            week_start: value.window.start,
            week_reset: value.window.reset,
            budget_stop: value.budget_stop,
            elapsed: value.elapsed,
            pace: value.pace,
            burn_per_hour: value.burn_per_hour,
            burn_basis: value.burn_basis.map(|basis| match basis {
                BurnBasis::Recent => "recent",
                BurnBasis::Average => "average",
            }),
            remaining_pct: value.remaining_pct,
            hours_to_reset: value.hours_to_reset,
            sustainable_pct_per_hour: value.sustainable_pct_per_hour,
            projected: value.projected,
            runs_out_at: value.runs_out_at,
            recommendation: recommendation(value.recommendation),
        }
    }
}

fn recommendation(value: Recommendation) -> &'static str {
    match value {
        Recommendation::Push => "push",
        Recommendation::Steady => "steady",
        Recommendation::Ease => "ease",
        Recommendation::Stop => "stop",
        Recommendation::Login => "login",
        Recommendation::Unknown => "unknown",
    }
}
