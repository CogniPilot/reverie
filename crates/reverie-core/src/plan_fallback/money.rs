//! Keep paid usage observations at a bounded write cadence and hold limit sightings in memory.
use std::collections::HashMap;

const HOUR_MS: f64 = 3_600_000.0;

pub fn extra_usage_due(previous: Option<f64>, now: f64) -> bool {
    previous.is_none_or(|last| now - last >= HOUR_MS)
}

#[derive(Clone, Copy)]
pub enum MoneyScreen {
    Limit,
    ExtraUsage,
    NoWarning,
}

#[derive(Default)]
pub struct MoneyObservations {
    limits: HashMap<Vec<u16>, f64>,
}

impl MoneyObservations {
    pub fn note(
        &mut self,
        account: Vec<u16>,
        screen: MoneyScreen,
        now: f64,
        extra_usage_at: Option<f64>,
    ) -> Option<f64> {
        match screen {
            MoneyScreen::Limit => {
                self.limits.insert(account, now);
                None
            }
            MoneyScreen::ExtraUsage => extra_usage_due(extra_usage_at, now).then_some(now),
            MoneyScreen::NoWarning => None,
        }
    }

    pub fn limit_at(&self, account: &[u16]) -> Option<f64> {
        self.limits.get(account).copied()
    }
}
