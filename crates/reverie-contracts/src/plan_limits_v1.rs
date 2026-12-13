//! Private protocol for account-wide limit observations.
use reverie_core::{
    plan_limits::{
        self, Assessment, Exhaustion, ProviderReading, ScreenReading, TerminalLimit, Window,
    },
    plan_pace::UsageWindow,
};
use serde::{Deserialize, Serialize};

pub const MAX_BYTES: usize = 4 << 20;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    now: f64,
    policy: Policy,
    rows: Vec<Row>,
    screens: Vec<Screen>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    near_reset_ms: f64,
    screen_limit_ms: f64,
    room_weekly: f64,
    room_five_hour: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Row {
    id: String,
    weekly: Option<f64>,
    weekly_reset_at: Option<f64>,
    five_hour: Option<f64>,
    five_hour_reset_at: Option<f64>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum WindowName {
    Weekly,
    FiveHour,
    Unnamed,
}

impl From<Option<Window>> for WindowName {
    fn from(window: Option<Window>) -> Self {
        match window {
            Some(Window::Weekly) => Self::Weekly,
            Some(Window::FiveHour) => Self::FiveHour,
            None => Self::Unnamed,
        }
    }
}

impl From<WindowName> for Option<Window> {
    fn from(window: WindowName) -> Self {
        match window {
            WindowName::Weekly => Some(Window::Weekly),
            WindowName::FiveHour => Some(Window::FiveHour),
            WindowName::Unnamed => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Screen {
    account_id: String,
    at: f64,
    limit: Limit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Limit {
    window: WindowName,
    reset_at: f64,
}

impl Request {
    pub fn assess(&self) -> Receipt<'_> {
        let readings: Vec<_> = self
            .rows
            .iter()
            .map(|row| ProviderReading {
                account_id: &row.id,
                weekly: UsageWindow {
                    used_percent: row.weekly,
                    reset_at: row.weekly_reset_at,
                },
                five_hour: UsageWindow {
                    used_percent: row.five_hour,
                    reset_at: row.five_hour_reset_at,
                },
            })
            .collect();
        let screens: Vec<_> = self
            .screens
            .iter()
            .map(|screen| ScreenReading {
                account_id: &screen.account_id,
                limit: TerminalLimit {
                    window: screen.limit.window.into(),
                    reset_at: screen.limit.reset_at,
                },
                observed_at: screen.at,
            })
            .collect();
        let policy = plan_limits::Policy {
            near_reset_ms: self.policy.near_reset_ms,
            screen_limit_ms: self.policy.screen_limit_ms,
            room_weekly: self.policy.room_weekly,
            room_five_hour: self.policy.room_five_hour,
        };
        plan_limits::assess(&readings, &screens, self.now, &policy).into()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt<'a> {
    limits: Vec<(&'a str, LimitView)>,
    expired_screens: Vec<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LimitView {
    window: WindowName,
    reset_at: Option<f64>,
    source: &'static str,
}

impl<'a> From<Assessment<'a>> for Receipt<'a> {
    fn from(assessment: Assessment<'a>) -> Self {
        Self {
            limits: assessment
                .limits
                .into_iter()
                .map(|row| {
                    let (window, reset_at, source) = match row.exhaustion {
                        Exhaustion::Reading { window, reset_at } => {
                            (Some(window), reset_at, "reading")
                        }
                        Exhaustion::Screen(limit) => (limit.window, Some(limit.reset_at), "screen"),
                    };
                    (
                        row.account_id,
                        LimitView {
                            window: window.into(),
                            reset_at,
                            source,
                        },
                    )
                })
                .collect(),
            expired_screens: assessment.expired_screens,
        }
    }
}
