//! Existing usage history file and the private batch request from the console.
use crate::plan_forecast_v1;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};
use std::collections::BTreeMap;

pub const FILE: &str = "plan-usage-history.json";
pub const MARKS_FILE: &str = "plan-usage-marks.json";
pub const MAX_FILE_BYTES: usize = 16 << 20;
pub const MAX_REQUEST_BYTES: usize = 20 << 20;

pub type History = BTreeMap<String, Vec<Sample>>;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub at: Number,
    pub weekly: Number,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub misattributed: Option<bool>,
    /// Preserve fields in an existing sample that this writer does not interpret.
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
#[serde(
    tag = "source",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Observation {
    Provider {
        account: String,
        weekly: Number,
        reset_at: Option<Number>,
    },
    Statusline {
        account: String,
        weekly: Number,
        reset_at: Option<Number>,
        as_of: Number,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub root: String,
    pub at: Number,
    pub observations: Vec<Observation>,
    #[serde(default)]
    pub pending: History,
    #[serde(default)]
    pub forecasts: Vec<plan_forecast_v1::Request>,
    pub move_impact: Option<plan_forecast_v1::MoveRequest>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub history: Option<History>,
    pub pending: History,
    pub saved: bool,
    pub error_code: Option<&'static str>,
    pub stale_before: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    #[serde(flatten)]
    pub history_report: Report,
    pub forecasts: BTreeMap<String, plan_forecast_v1::Receipt>,
    pub move_impact: Option<plan_forecast_v1::MoveReceipt>,
    pub suggestions: BTreeMap<&'static str, String>,
}
