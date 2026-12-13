//! Cost observations and plan burn values for the private forecast request.
use reverie_core::plan_burn::{self, CachedCheck, Check, CostSample, Fit, Tier};
use serde::{Deserialize, Serialize, de::IgnoredAny};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub sessions: Vec<Session>,
    pub cached: Option<Cache>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub costs: Vec<Cost>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum Cost {
    Reading { at: f64, cost: f64 },
    Invalid(IgnoredAny),
}

impl Cost {
    pub fn sample(&self) -> Option<CostSample> {
        match self {
            Self::Reading { at, cost } => Some(CostSample {
                at: *at,
                cost: *cost,
            }),
            Self::Invalid(_) => None,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(remote = "Check", deny_unknown_fields)]
struct CheckFields {
    realtime: f64,
    steady: f64,
    n: usize,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(transparent)]
struct CheckValue(#[serde(with = "CheckFields")] Check);

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cache {
    at: f64,
    week_reset: Option<f64>,
    check: Option<CheckValue>,
}

impl From<CachedCheck> for Cache {
    fn from(entry: CachedCheck) -> Self {
        Self {
            at: entry.at,
            week_reset: entry.week_reset,
            check: entry.check.map(CheckValue),
        }
    }
}

impl From<Cache> for CachedCheck {
    fn from(entry: Cache) -> Self {
        Self {
            at: entry.at,
            week_reset: entry.week_reset,
            check: entry.check.map(|check| check.0),
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversion {
    pct_per_usd: f64,
    low: f64,
    high: f64,
    basis: &'static str,
    tier: Option<&'static str>,
}

impl From<plan_burn::Conversion> for Conversion {
    fn from(value: plan_burn::Conversion) -> Self {
        Self {
            pct_per_usd: value.pct_per_usd,
            low: value.low,
            high: value.high,
            basis: if value.learned { "learned" } else { "prior" },
            tier: value.tier.map(|tier| match tier {
                Tier::One => "1x",
                Tier::Five => "5x",
                Tier::Twenty => "20x",
            }),
        }
    }
}

#[derive(Serialize)]
#[serde(remote = "Fit", rename_all = "camelCase")]
struct FitFields {
    mae_per_hour: f64,
    bias_per_hour: f64,
    n: usize,
}

#[derive(Serialize)]
#[serde(transparent)]
struct FitValue(#[serde(with = "FitFields")] Fit);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Agent {
    session_id: String,
    name: String,
    usd_per_hour: Option<f64>,
    pct_per_hour: Option<f64>,
    share: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub conversion: Conversion,
    fit: Option<FitValue>,
    burn_check: Option<CheckValue>,
    realtime_per_hour: f64,
    realtime_low: f64,
    realtime_high: f64,
    usd_per_hour: f64,
    agents: Vec<Agent>,
}

impl Report {
    pub fn session_rate(&self, id: &str) -> Option<f64> {
        self.agents
            .iter()
            .find(|agent| agent.session_id == id)?
            .usd_per_hour
    }

    pub fn reported_rate(&self) -> Option<f64> {
        self.agents
            .iter()
            .any(|agent| agent.usd_per_hour.is_some())
            .then_some(self.realtime_per_hour)
    }
}

impl From<plan_burn::Burn<'_>> for Report {
    fn from(burn: plan_burn::Burn<'_>) -> Self {
        Self {
            conversion: burn.conversion.into(),
            fit: burn.fit.map(FitValue),
            burn_check: burn.check.check.map(CheckValue),
            realtime_per_hour: burn.realtime_per_hour,
            realtime_low: burn.realtime_low,
            realtime_high: burn.realtime_high,
            usd_per_hour: burn.usd_per_hour,
            agents: burn
                .agents
                .into_iter()
                .map(|agent| Agent {
                    session_id: agent.id.into(),
                    name: agent.name.into(),
                    usd_per_hour: agent.usd_per_hour,
                    pct_per_hour: agent.pct_per_hour,
                    share: agent.share,
                })
                .collect(),
        }
    }
}
