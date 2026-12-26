//! A plan preview needs only a verdict, while pane contents stay on the laptop.
use super::BOUND;
use serde::{Deserialize, Serialize};

const PURPOSE: &str = "reverie-boxed-plan-activity-v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanActivity {
    Idle,
    Unconfirmed,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Report<'a> {
    version: u8,
    purpose: &'a str,
    activity: PlanActivity,
}

impl PlanActivity {
    pub fn encode(self) -> serde_json::Result<String> {
        serde_json::to_string(&Report {
            version: 1,
            purpose: PURPOSE,
            activity: self,
        })
    }

    pub fn decode(wire: &str) -> Option<Self> {
        if wire.len() > BOUND {
            return None;
        }
        let report: Report<'_> = serde_json::from_str(wire).ok()?;
        (report.version == 1 && report.purpose == PURPOSE).then_some(report.activity)
    }
}
