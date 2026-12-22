//! Decide whether a goal loop may start or continue on the current plan.
pub use crate::plan_fallback::MoneyScreen as Screen;
use crate::plan_fallback::{EXTRA_USAGE_HOLD_MS, recent};

const GOAL_LIMIT_HOLD_MS: f64 = 5.0 * 60.0 * 60_000.0;

#[derive(Clone, Copy)]
pub enum ExtraUsage {
    Unknown,
    NeverObserved,
    ObservedAt(f64),
}

pub struct Billing {
    pub subscription: bool,
    pub readable: bool,
    pub pay_per_use: bool,
    pub extra_usage: ExtraUsage,
    pub limit_at: Option<f64>,
}

impl Billing {
    pub fn refusal(
        &self,
        now: f64,
        permit_extra_usage: bool,
        screen: Screen,
    ) -> Option<&'static str> {
        if !self.subscription {
            return Some("it runs on an API key or an endpoint of its own, which bills per use");
        }
        if !self.readable {
            return Some("the office cannot read how its plan bills");
        }
        if self.pay_per_use {
            return Some("its plan bills per use");
        }
        if permit_extra_usage {
            return None;
        }
        self.usage_refusal(now, screen)
    }

    fn usage_refusal(&self, now: f64, screen: Screen) -> Option<&'static str> {
        let observed = match self.extra_usage {
            ExtraUsage::Unknown => {
                return Some(
                    "the office cannot tell whether extra (paid) usage was seen on its plan",
                );
            }
            ExtraUsage::NeverObserved => None,
            ExtraUsage::ObservedAt(at) => Some(at),
        };
        if recent(observed, now, EXTRA_USAGE_HOLD_MS) {
            return Some("extra (paid) usage was seen on its plan this week");
        }
        if recent(self.limit_at, now, GOAL_LIMIT_HOLD_MS) {
            return Some("its plan reached a usage limit in the last five hours");
        }
        match screen {
            Screen::Limit => Some("its plan is at a usage limit"),
            Screen::ExtraUsage => Some("its screen shows extra (paid) usage"),
            Screen::NoWarning => None,
        }
    }
}
