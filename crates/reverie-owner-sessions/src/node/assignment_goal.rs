//! Bridge paired Office observations to the shared assignment-goal policy.
pub mod admission;
pub mod rules;
pub mod store;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::assignment_goal::{
    self, Desired, Indicator, Observation, Plan, Record, Resume, Shown, Stall, State, Update,
};

#[napi(object)]
pub struct GoalDesired {
    pub text: Utf16String,
    pub items: Vec<Utf16String>,
    pub total: u32,
    pub key: Utf16String,
}

#[napi(object)]
pub struct GoalShown {
    pub text: Utf16String,
    pub items: Vec<Utf16String>,
    pub at: f64,
    pub key: Option<Utf16String>,
}

#[napi(object)]
pub struct GoalRecord {
    pub text: Utf16String,
    pub items: Vec<Utf16String>,
    pub at: f64,
    pub key: Option<Utf16String>,
    pub state: String,
    pub previous: Option<GoalShown>,
}

#[napi(object)]
pub struct GoalIndicator {
    pub state: String,
    pub max_age_ms: Option<f64>,
}

#[napi(object)]
pub struct GoalObservation {
    pub desired: Option<GoalDesired>,
    pub record: Option<GoalRecord>,
    pub indicator: GoalIndicator,
    pub now: f64,
    pub new_conversation_at: f64,
    pub seen_set_at: Option<f64>,
    pub lost_to_sign_in: Option<bool>,
}

#[napi(object)]
#[derive(Default)]
pub struct GoalPlan {
    pub kind: String,
    pub why: Option<String>,
    pub record: Option<GoalRecord>,
    pub goal: Option<GoalDesired>,
    pub replaces: Option<bool>,
    pub shown: Option<GoalShown>,
    pub again: Option<String>,
}

impl GoalRecord {
    fn record<'a>(
        &'a self,
        items: &'a [&'a [u16]],
        previous: Option<Shown<'a>>,
    ) -> napi::Result<Record<'a>> {
        let state = State::from_code(&self.state)
            .ok_or_else(|| napi::Error::from_reason("unknown assignment goal state"))?;
        Ok(Record {
            goal: Shown {
                text: &self.text,
                items,
                at: self.at,
                key: self.key.as_deref(),
            },
            state,
            previous,
        })
    }
}

impl From<Shown<'_>> for GoalShown {
    fn from(shown: Shown<'_>) -> Self {
        Self {
            text: utf16(shown.text),
            items: render_items(shown.items),
            at: shown.at,
            key: shown.key.map(utf16),
        }
    }
}

impl From<Update<'_>> for GoalRecord {
    fn from(update: Update<'_>) -> Self {
        let goal = GoalShown::from(update.goal);
        Self {
            text: goal.text,
            items: goal.items,
            at: goal.at,
            key: goal.key,
            state: update.state.code().into(),
            previous: None,
        }
    }
}

fn utf16(text: &[u16]) -> Utf16String {
    Utf16String::from(text.to_vec())
}

fn item_views(items: &[Utf16String]) -> Vec<&[u16]> {
    items.iter().map(|id| &**id).collect()
}

fn render_items(items: &[&[u16]]) -> Vec<Utf16String> {
    items.iter().map(|id| utf16(id)).collect()
}

fn wait_plan(kind: &str, why: &str, update: Option<Update<'_>>) -> GoalPlan {
    GoalPlan {
        kind: kind.into(),
        why: Some(why.into()),
        record: update.map(Into::into),
        ..GoalPlan::default()
    }
}

#[napi]
pub fn office_assignment_goal_plan(input: GoalObservation) -> napi::Result<GoalPlan> {
    let indicator = match input.indicator.state.as_str() {
        "none" => Indicator::Absent,
        "set" => Indicator::Active {
            max_age_ms: input.indicator.max_age_ms,
        },
        _ => {
            return Err(napi::Error::from_reason(
                "unknown assignment goal indicator",
            ));
        }
    };
    let desired_items = input
        .desired
        .as_ref()
        .map(|goal| item_views(&goal.items))
        .unwrap_or_default();
    let desired = input.desired.as_ref().map(|goal| Desired {
        text: &goal.text,
        items: &desired_items,
        total: goal.total as usize,
        key: &goal.key,
    });
    let record_items = input
        .record
        .as_ref()
        .map(|goal| item_views(&goal.items))
        .unwrap_or_default();
    let previous = input
        .record
        .as_ref()
        .and_then(|record| record.previous.as_ref());
    let previous_items = previous
        .map(|goal| item_views(&goal.items))
        .unwrap_or_default();
    let previous = previous.map(|goal| Shown {
        text: &goal.text,
        items: &previous_items,
        at: goal.at,
        key: goal.key.as_deref(),
    });
    let record = input
        .record
        .as_ref()
        .map(|goal| goal.record(&record_items, previous))
        .transpose()?;
    let plan = Observation {
        desired,
        record,
        indicator,
        now: input.now,
        new_conversation_at: input.new_conversation_at,
        seen_set_at: input.seen_set_at,
        lost_to_sign_in: input.lost_to_sign_in.unwrap_or_default(),
    }
    .plan();
    Ok(match plan {
        Plan::Wait { why, update } => wait_plan("none", why, update),
        Plan::Leave { why, update } => wait_plan("leave", why, update),
        Plan::Set {
            shown,
            after_sign_in,
        } => {
            let shown = shown.map(GoalShown::from);
            GoalPlan {
                kind: "set".into(),
                goal: input.desired,
                replaces: Some(shown.is_some()),
                shown,
                again: after_sign_in.then(|| "sign-in".into()),
                ..GoalPlan::default()
            }
        }
        Plan::Clear => GoalPlan {
            kind: "clear".into(),
            ..GoalPlan::default()
        },
    })
}

#[napi]
pub fn office_assignment_goal_indicator(screen: String) -> GoalIndicator {
    match assignment_goal::indicator(&screen) {
        Indicator::Absent => GoalIndicator {
            state: "none".into(),
            max_age_ms: None,
        },
        Indicator::Active { max_age_ms } => GoalIndicator {
            state: "set".into(),
            max_age_ms,
        },
    }
}

#[napi]
pub fn office_assignment_goal_lost_to_sign_in(screen: String) -> bool {
    assignment_goal::lost_to_sign_in(&screen)
}

#[napi(object)]
pub struct ResumeRecord {
    pub count: u32,
    pub last_at: f64,
}

impl From<ResumeRecord> for Resume {
    fn from(value: ResumeRecord) -> Self {
        Self {
            count: value.count,
            last_at: value.last_at,
        }
    }
}

#[napi(object)]
pub struct StallInput {
    pub idle_since: f64,
    pub background: bool,
    pub now: f64,
    pub resumed: Option<ResumeRecord>,
}

#[napi]
pub fn office_assignment_goal_resume_due(input: StallInput) -> Option<f64> {
    Stall {
        idle_since: input.idle_since,
        background: input.background,
        now: input.now,
        resumed: input.resumed.map(Into::into),
    }
    .due_at()
}

#[napi]
pub fn office_assignment_goal_resume_sent(
    now: f64,
    published_at: f64,
    previous: Option<ResumeRecord>,
) -> ResumeRecord {
    let resume = Resume::sent(now, published_at, previous.map(Into::into));
    ResumeRecord {
        count: resume.count,
        last_at: resume.last_at,
    }
}
