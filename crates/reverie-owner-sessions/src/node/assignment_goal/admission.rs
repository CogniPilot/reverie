use super::GoalDesired;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::{
    assignment_goal::{billing, prompt},
    plan_fallback,
};

#[napi(object)]
pub struct GoalCard {
    pub id: Utf16String,
    pub title: Utf16String,
    pub status: String,
}

#[napi]
pub fn office_assignment_goal_text(items: Vec<GoalCard>) -> Option<GoalDesired> {
    let cards: Vec<_> = items
        .iter()
        .map(|item| prompt::Card {
            id: &item.id,
            title: &item.title,
            status: &item.status,
        })
        .collect();
    let prompt = prompt::assemble(&cards)?;
    Some(GoalDesired {
        text: prompt.text.into(),
        items: prompt
            .items
            .into_iter()
            .map(|item| item.to_vec().into())
            .collect(),
        total: u32::try_from(prompt.total).ok()?,
        key: prompt.key.into(),
    })
}

#[napi]
pub fn office_assignment_goal_resume_line() -> String {
    prompt::resume_line()
}

#[napi(object)]
pub struct GoalBillingInput {
    pub subscription: bool,
    pub readable: bool,
    pub pay_per_use: bool,
    pub extra_usage_known: bool,
    pub extra_usage_at: Option<f64>,
    pub limit_at: Option<f64>,
    pub permit_extra_usage: bool,
    pub screen: Option<String>,
    pub now: f64,
}

#[napi]
pub fn office_assignment_goal_billing(input: GoalBillingInput) -> napi::Result<Option<String>> {
    let extra_usage = match (input.extra_usage_known, input.extra_usage_at) {
        (false, _) => billing::ExtraUsage::Unknown,
        (true, None) => billing::ExtraUsage::NeverObserved,
        (true, Some(at)) => billing::ExtraUsage::ObservedAt(at),
    };
    let screen = match input.screen.as_deref() {
        Some("limit") => billing::Screen::Limit,
        Some("extra-usage") => billing::Screen::ExtraUsage,
        None => billing::Screen::NoWarning,
        Some(_) => return Err(napi::Error::from_reason("unknown plan usage observation")),
    };
    let facts = billing::Billing {
        subscription: input.subscription,
        readable: input.readable,
        pay_per_use: input.pay_per_use,
        extra_usage,
        limit_at: input.limit_at,
    };
    Ok(facts
        .refusal(input.now, input.permit_extra_usage, screen)
        .map(str::to_owned))
}

#[napi]
pub fn office_plan_extra_usage_hold_ms() -> f64 {
    plan_fallback::EXTRA_USAGE_HOLD_MS
}
