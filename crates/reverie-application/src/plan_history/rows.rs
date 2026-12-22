//! Select quota observations and build the Plans rows in one history exchange.
use super::Snapshot;
use crate::subscription_usage::Reading as ProviderReading;
use reverie_contracts::{
    plan_burn_v1,
    plan_forecast_v1::{self, PlotPoint},
    plan_usage_history_v1::{MAX_REQUEST_BYTES, Observation, Refresh},
    provider_usage::Usage as ProviderUsage,
    subscription_profiles_v1::Provider,
};
use serde::{Deserialize, Serialize};
use serde_json::Number;
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    at: Number,
    accounts: Vec<Account>,
    coordinator_ids: HashSet<String>,
    include_points: bool,
    move_impact: Option<plan_forecast_v1::MoveRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    subject: Subject,
    reading: Reading,
    statusline: Option<Statusline>,
    burn: Option<plan_burn_v1::Request>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Subject {
    pub id: String,
    pub label: String,
    pub provider: Provider,
    pub profile_id: Option<String>,
    pub acct_name: Option<String>,
    pub is_default: bool,
    pub sessions: Vec<Session>,
}

#[derive(Deserialize, Serialize)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub mode: String,
    pub status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reading {
    status: String,
    auth_state: Option<String>,
    updated_at: Number,
    usage_error: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Statusline {
    updated_at: Number,
    usage: Usage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Usage {
    five_hour: Option<Window>,
    seven_day: Option<Window>,
    banked_resets: Option<BankedResets>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    used_percentage: Option<Number>,
    reset_at: Option<Number>,
}

impl From<&Window> for plan_forecast_v1::Window {
    fn from(window: &Window) -> Self {
        Self {
            used_percent: window.used_percentage.as_ref().and_then(Number::as_f64),
            reset_at: window.reset_at.as_ref().and_then(Number::as_f64),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct BankedResets {
    available_count: f64,
    earliest_expires_at: Option<f64>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    Provider,
    Statusline,
    History,
}

pub(super) struct Selected {
    subject: Subject,
    reading: Reading,
    source: Option<Source>,
    as_of: Option<Number>,
    orchestrator: bool,
    signed_in: bool,
}

pub(super) fn decode(wire: &str) -> Option<Request> {
    if wire.len() > MAX_REQUEST_BYTES {
        return None;
    }
    serde_json::from_str(wire).ok()
}

impl Request {
    pub fn current(
        at: u64,
        accounts: Vec<Account>,
        coordinator_ids: HashSet<String>,
        move_impact: Option<plan_forecast_v1::MoveRequest>,
    ) -> Self {
        Self {
            at: at.into(),
            accounts,
            coordinator_ids,
            include_points: false,
            move_impact,
        }
    }

    pub(super) fn prepare(self) -> (Refresh, Vec<Selected>) {
        let mut refresh = Refresh {
            at: self.at,
            observations: Vec::new(),
            forecasts: Vec::with_capacity(self.accounts.len()),
            move_impact: self.move_impact,
        };
        let accounts = self
            .accounts
            .into_iter()
            .map(|account| {
                let (selected, burn) = account.select(&self.coordinator_ids);
                refresh.observations.extend(selected.observation());
                refresh
                    .forecasts
                    .push(selected.forecast(self.include_points, burn));
                selected
            })
            .collect();
        (refresh, accounts)
    }
}

impl Account {
    pub fn observed(
        at: u64,
        subject: Subject,
        reading: Option<&ProviderReading>,
        costs: Option<Vec<plan_burn_v1::Session>>,
    ) -> Self {
        Self {
            subject,
            reading: reading.map_or_else(|| Reading::unavailable(at), Reading::from),
            statusline: None,
            burn: costs.map(|sessions| plan_burn_v1::Request {
                sessions,
                cached: None,
            }),
        }
    }

    fn select(self, coordinators: &HashSet<String>) -> (Selected, Option<plan_burn_v1::Request>) {
        let Self {
            subject,
            mut reading,
            statusline,
            burn,
        } = self;
        let signed_in = reading
            .auth_state
            .as_deref()
            .map_or_else(|| reading.status == "ready", |auth| auth == "signed-in");
        let (source, as_of) = if reading.usage.is_some() {
            (Some(Source::Provider), Some(reading.updated_at.clone()))
        } else if subject.provider == Provider::Anthropic
            && (signed_in || reading.status == "ready")
            && let Some(statusline) = statusline
        {
            reading.usage = Some(statusline.usage);
            (Some(Source::Statusline), Some(statusline.updated_at))
        } else {
            (None, None)
        };
        let orchestrator = subject
            .sessions
            .iter()
            .any(|session| coordinators.contains(&session.id));
        (
            Selected {
                subject,
                reading,
                source,
                as_of,
                orchestrator,
                signed_in,
            },
            burn,
        )
    }
}

impl Reading {
    fn unavailable(at: u64) -> Self {
        Self {
            status: "unavailable".into(),
            auth_state: None,
            updated_at: at.into(),
            usage_error: None,
            usage: None,
        }
    }
}

impl From<&ProviderReading> for Reading {
    fn from(reading: &ProviderReading) -> Self {
        Self {
            status: reading.status.label().into(),
            auth_state: Some(reading.auth_state.into()),
            updated_at: reading.updated_at.into(),
            usage_error: reading.usage_error.map(str::to_owned),
            usage: reading.usage.as_ref().map(Into::into),
        }
    }
}

impl From<&ProviderUsage> for Usage {
    fn from(usage: &ProviderUsage) -> Self {
        let window = |(percent, at)| Window {
            used_percentage: Number::from_f64(percent),
            reset_at: Some(Number::from(at)),
        };
        Self {
            five_hour: usage.five_hour().map(window),
            seven_day: usage.seven_day().map(window),
            banked_resets: usage.banked_resets().map(|(count, expiry)| BankedResets {
                available_count: count,
                earliest_expires_at: expiry.map(|at| at as f64),
            }),
        }
    }
}

impl Selected {
    fn observation(&self) -> Option<Observation> {
        let weekly = self.reading.usage.as_ref()?.seven_day.as_ref()?;
        let account = self.subject.id.clone();
        let reset_at = weekly.reset_at.clone();
        let weekly = weekly.used_percentage.clone()?;
        match self.source? {
            Source::Provider => Some(Observation::Provider {
                account,
                weekly,
                reset_at,
            }),
            Source::Statusline => Some(Observation::Statusline {
                account,
                weekly,
                reset_at,
                as_of: self.as_of.clone()?,
            }),
            Source::History => None,
        }
    }

    fn forecast(
        &self,
        include_points: bool,
        burn: Option<plan_burn_v1::Request>,
    ) -> plan_forecast_v1::Request {
        let usage = self.reading.usage.as_ref();
        let anthropic = self.subject.provider == Provider::Anthropic;
        plan_forecast_v1::Request {
            account: self.subject.id.clone(),
            label: self.subject.label.clone(),
            provider: Some(self.subject.provider),
            signed_in: self.signed_in,
            five_hour: usage
                .and_then(|usage| usage.five_hour.as_ref())
                .map(Into::into),
            seven_day: usage
                .and_then(|usage| usage.seven_day.as_ref())
                .map(Into::into),
            banked_expiry: usage
                .and_then(|usage| usage.banked_resets.as_ref())
                .filter(|banked| banked.available_count != 0.0)
                .and_then(|banked| banked.earliest_expires_at),
            allow_saved_reading: anthropic
                && self.source.is_none()
                && (self.signed_in || self.reading.status == "ready"),
            include_points,
            burn: if anthropic { burn } else { None },
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    accounts: Vec<Row>,
    points: BTreeMap<String, Vec<PlotPoint>>,
    impact: Option<plan_forecast_v1::MoveReceipt>,
    suggestions: BTreeMap<&'static str, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    #[serde(flatten)]
    subject: Subject,
    signed_in: bool,
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    auth_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage_error: Option<String>,
    history_error: Option<String>,
    history_status: HistoryStatus,
    updated_at: Number,
    usage_source: Option<Source>,
    usage_as_of: Option<f64>,
    usage_stale: bool,
    pace: plan_forecast_v1::Pace,
    banked_resets: Option<BankedResets>,
    orchestrator: bool,
    agent_burn: Option<plan_burn_v1::Report>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct HistoryStatus {
    server_started_at: u64,
    saved_at: Option<u64>,
}

impl View {
    pub fn into_quotas(self) -> (Vec<Row>, Option<plan_forecast_v1::MoveReceipt>) {
        (self.accounts, self.impact)
    }

    pub(super) fn new(
        accounts: Vec<Selected>,
        mut history: Snapshot,
        started: u64,
    ) -> Option<Self> {
        let mut points = BTreeMap::new();
        let status = HistoryStatus {
            server_started_at: started,
            saved_at: history.saved_at,
        };
        let accounts = accounts
            .into_iter()
            .map(|selected| {
                let forecast = history.forecasts.projections.remove(&selected.subject.id)?;
                if let Some(curve) = forecast.points {
                    points.insert(selected.subject.id.clone(), curve);
                }
                Some(selected.row(
                    forecast.pace,
                    forecast.saved_reading_at,
                    forecast.agent_burn,
                    &history,
                    status,
                ))
            })
            .collect::<Option<_>>()?;
        Some(Self {
            accounts,
            points,
            impact: history.forecasts.impact,
            suggestions: history.forecasts.suggestions,
        })
    }
}

impl Row {
    pub fn has_session(&self, id: &str) -> bool {
        self.subject.sessions.iter().any(|session| session.id == id)
    }
}

impl Selected {
    fn row(
        self,
        pace: plan_forecast_v1::Pace,
        saved: Option<f64>,
        agent_burn: Option<plan_burn_v1::Report>,
        history: &Snapshot,
        history_status: HistoryStatus,
    ) -> Row {
        let (usage_source, usage_as_of) = saved.map_or_else(
            || (self.source, self.as_of.and_then(|value| value.as_f64())),
            |at| (Some(Source::History), Some(at)),
        );
        Row {
            subject: self.subject,
            signed_in: self.signed_in,
            status: self.reading.status,
            auth_state: self.reading.auth_state,
            usage_error: self.reading.usage_error,
            history_error: history.error.clone(),
            history_status,
            updated_at: self.reading.updated_at,
            usage_source,
            usage_as_of,
            usage_stale: !matches!(usage_source, Some(Source::Provider))
                && usage_as_of
                    .is_some_and(|at| history.stale_before.is_none_or(|before| at < before)),
            pace,
            banked_resets: self.reading.usage.and_then(|usage| usage.banked_resets),
            orchestrator: self.orchestrator,
            agent_burn,
        }
    }
}
