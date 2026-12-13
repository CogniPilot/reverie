//! Private inputs and results for automated plan destination policies.
use crate::plan_rebalance_v1;
use reverie_core::plan_fallback::{Candidate, Destination, Policy, Refusal, Selection};
use serde::{Deserialize, Serialize};

pub const MAX_BYTES: usize = 4 << 20;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub now: f64,
    pub plans: Vec<ObservedPlan>,
    pub policy: ObservedPolicy,
    pub selection: Option<RequestedSelection>,
    pub rebalance: Option<plan_rebalance_v1::Request>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedPlan {
    id: String,
    provider: String,
    signed_in: bool,
    unusable: bool,
    five_hour: Option<f64>,
    weekly: Option<f64>,
    pay_per_use: bool,
    harness: bool,
    occupants: u64,
    extra_usage_at: Option<f64>,
    failed_at: Option<f64>,
    veto: Option<String>,
}

impl<'a> From<&'a ObservedPlan> for Candidate<'a> {
    fn from(plan: &'a ObservedPlan) -> Self {
        Self {
            id: &plan.id,
            provider: &plan.provider,
            signed_in: plan.signed_in,
            unusable: plan.unusable,
            five_hour: plan.five_hour,
            weekly: plan.weekly,
            pay_per_use: plan.pay_per_use,
            harness: plan.harness,
            occupants: plan.occupants,
            extra_usage_at: plan.extra_usage_at,
            failed_at: plan.failed_at,
            veto: plan.veto.as_deref(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedPolicy {
    room_five_hour: f64,
    room_weekly: f64,
    extra_usage_ms: f64,
    failed_target_ms: f64,
}

impl From<ObservedPolicy> for Policy {
    fn from(input: ObservedPolicy) -> Self {
        Self {
            room_five_hour: input.room_five_hour,
            room_weekly: input.room_weekly,
            extra_usage_ms: input.extra_usage_ms,
            failed_target_ms: input.failed_target_ms,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestedSelection {
    current_account_id: String,
    current_provider: String,
    last_resort: bool,
}

impl<'a> From<&'a RequestedSelection> for Selection<'a> {
    fn from(input: &'a RequestedSelection) -> Self {
        Self {
            current_id: &input.current_account_id,
            current_provider: &input.current_provider,
            last_resort: input.last_resort,
        }
    }
}

#[derive(Serialize)]
pub struct Reply {
    pub refusals: Vec<Option<RefusalView>>,
    pub destination: Option<DestinationView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projections: Option<Vec<Option<plan_rebalance_v1::View>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<Vec<usize>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DestinationView {
    index: usize,
    tier: &'static str,
    last_resort: bool,
}

impl From<Destination> for DestinationView {
    fn from(value: Destination) -> Self {
        Self {
            index: value.index,
            tier: if value.same_provider {
                "same-provider"
            } else {
                "other-provider"
            },
            last_resort: value.last_resort,
        }
    }
}

#[derive(Serialize)]
pub struct RefusalView {
    code: &'static str,
    why: String,
}

impl From<Refusal<'_>> for RefusalView {
    fn from(value: Refusal<'_>) -> Self {
        let (code, why) = match value {
            Refusal::PayPerUse => ("pay-per-use", "it is billed per use"),
            Refusal::NoHarness => ("no-harness", "the office cannot start an agent on it"),
            Refusal::Unusable => ("unusable", "it cannot be used itself"),
            Refusal::SignedOut => ("signed-out", "it is not signed in"),
            Refusal::ExtraUsage => ("extra-usage", "extra (paid) usage was seen on it"),
            Refusal::UsageUnread => (
                "usage-unread",
                "the office has no recent usage reading of it, so it is chosen only when no plan with one qualifies",
            ),
            Refusal::RecentFailure => ("recent-failure", "a move there failed recently"),
            Refusal::Veto(why) => ("veto", why),
            Refusal::NearLimit { five_hour, weekly } => {
                return Self {
                    code: "near-limit",
                    why: format!(
                        "it is near its limit (five-hour {} %, week {} %)",
                        whole(five_hour),
                        whole(weekly)
                    ),
                };
            }
        };
        Self {
            code,
            why: why.into(),
        }
    }
}

fn whole(value: f64) -> f64 {
    let lower = value.floor();
    if value - lower >= 0.5 {
        lower + 1.0
    } else {
        lower + 0.0
    }
}
