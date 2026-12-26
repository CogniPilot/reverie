//! Choose a subscription destination from current office observations.
use std::cmp::Ordering;

mod money;
mod screen;
pub use money::{MoneyObservations, MoneyScreen, extra_usage_due};
pub use screen::{Observation, bottom_rows, observe};

pub const EXTRA_USAGE_HOLD_MS: f64 = 7.0 * 24.0 * 60.0 * 60_000.0;

#[derive(Clone, Copy)]
pub struct Candidate<'a> {
    pub id: &'a str,
    pub provider: &'a str,
    pub signed_in: bool,
    pub unusable: bool,
    pub five_hour: Option<f64>,
    pub weekly: Option<f64>,
    pub pay_per_use: bool,
    pub harness: bool,
    pub occupants: u64,
    pub extra_usage_at: Option<f64>,
    pub failed_at: Option<f64>,
    pub veto: Option<&'a str>,
}

pub struct Policy {
    pub room_five_hour: f64,
    pub room_weekly: f64,
    pub extra_usage_ms: f64,
    pub failed_target_ms: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refusal<'a> {
    PayPerUse,
    NoHarness,
    Unusable,
    SignedOut,
    ExtraUsage,
    UsageUnread,
    NearLimit { five_hour: f64, weekly: f64 },
    RecentFailure,
    Veto(&'a str),
}

#[derive(Clone, Copy)]
pub struct Selection<'a> {
    pub current_id: &'a str,
    pub current_provider: &'a str,
    pub last_resort: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Destination {
    pub index: usize,
    pub same_provider: bool,
    pub last_resort: bool,
}

pub struct Decision<'a> {
    pub refusals: Vec<Option<Refusal<'a>>>,
    pub destination: Option<Destination>,
}

pub fn decide<'a>(
    plans: &[Candidate<'a>],
    now: f64,
    policy: &Policy,
    selection: Option<Selection<'_>>,
) -> Decision<'a> {
    let eligible = |plan: &Candidate<'_>| selection.is_none_or(|pick| pick.current_id != plan.id);
    let refusals: Vec<_> = plans
        .iter()
        .map(|plan| {
            eligible(plan)
                .then(|| refusal(plan, now, policy, false))
                .flatten()
        })
        .collect();
    let destination = selection.and_then(|pick| {
        let strict = best(plans, pick, |index| refusals[index].is_none(), false);
        strict.or_else(|| {
            if !pick.last_resort {
                return None;
            }
            best(
                plans,
                pick,
                |index| refusal(&plans[index], now, policy, true).is_none(),
                true,
            )
        })
    });
    Decision {
        refusals,
        destination,
    }
}

fn best(
    plans: &[Candidate<'_>],
    pick: Selection<'_>,
    available: impl Fn(usize) -> bool,
    last_resort: bool,
) -> Option<Destination> {
    let (index, plan) = plans
        .iter()
        .enumerate()
        .filter(|(index, plan)| plan.id != pick.current_id && available(*index))
        .min_by(|(_, a), (_, b)| {
            (a.provider != pick.current_provider)
                .cmp(&(b.provider != pick.current_provider))
                .then_with(|| spread(a, b))
        })?;
    Some(Destination {
        index,
        same_provider: plan.provider == pick.current_provider,
        last_resort,
    })
}

fn spread(a: &Candidate<'_>, b: &Candidate<'_>) -> Ordering {
    let used = |plan: &Candidate<'_>| {
        plan.five_hour
            .unwrap_or(100.0)
            .max(plan.weekly.unwrap_or(100.0))
    };
    a.occupants
        .cmp(&b.occupants)
        .then_with(|| used(a).partial_cmp(&used(b)).unwrap_or(Ordering::Equal))
        .then_with(|| a.id.encode_utf16().cmp(b.id.encode_utf16()))
}

fn refusal<'a>(
    plan: &Candidate<'a>,
    now: f64,
    policy: &Policy,
    allow_unread: bool,
) -> Option<Refusal<'a>> {
    if plan.pay_per_use {
        return Some(Refusal::PayPerUse);
    }
    if !plan.harness {
        return Some(Refusal::NoHarness);
    }
    if plan.unusable {
        return Some(Refusal::Unusable);
    }
    if !plan.signed_in {
        return Some(Refusal::SignedOut);
    }
    if recent(plan.extra_usage_at, now, policy.extra_usage_ms) {
        return Some(Refusal::ExtraUsage);
    }
    if let Some(reason) = reading_refusal(plan, policy, allow_unread) {
        return Some(reason);
    }
    if recent(plan.failed_at, now, policy.failed_target_ms) {
        return Some(Refusal::RecentFailure);
    }
    plan.veto.map(Refusal::Veto)
}

pub(crate) fn recent(at: Option<f64>, now: f64, duration: f64) -> bool {
    at.is_some_and(|at| now - at < duration)
}

fn reading_refusal(
    plan: &Candidate<'_>,
    policy: &Policy,
    allow_unread: bool,
) -> Option<Refusal<'static>> {
    match plan.five_hour.zip(plan.weekly) {
        Some((five_hour, weekly))
            if five_hour >= policy.room_five_hour || weekly >= policy.room_weekly =>
        {
            Some(Refusal::NearLimit { five_hour, weekly })
        }
        None if !allow_unread => Some(Refusal::UsageUnread),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
